use crate::api::CDataType;
use crate::api::encoding::{OdbcEncoding, write_string_bytes_i32, write_string_chars};
use crate::api::error::AssociatedStatementNotPreparedSnafu;
use crate::api::handle_registry::HandleGuard;
use crate::api::types::{DescriptorAccess, DescriptorKind, State, Statement, StatementState};
use crate::api::utils::{
    IrdFieldValue, compute_ird_concise_type, compute_ird_field, compute_ird_name,
    compute_ird_nullable, compute_ird_octet_length, compute_ird_precision, compute_ird_scale,
    compute_ird_verbose_type,
};
use crate::api::{DescField, OdbcResult, desc_from_handle};
use crate::conversion::warning::Warnings;
use arrow::array::RecordBatchReader;
use odbc_sys as sql;
use snafu::OptionExt;
use tracing;

/// Get a descriptor field value.
pub fn get_desc_field<E: OdbcEncoding>(
    desc_handle: sql::Handle,
    rec_number: sql::SmallInt,
    field_identifier: sql::SmallInt,
    value_ptr: sql::Pointer,
    buffer_length: sql::Integer,
    string_length_ptr: *mut sql::Integer,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    tracing::debug!(
        "get_desc_field: desc_handle={:?}, rec_number={}, field_identifier={}",
        desc_handle,
        rec_number,
        field_identifier
    );

    if value_ptr.is_null() {
        tracing::error!("get_desc_field: value_ptr is null");
        return crate::api::error::NullPointerSnafu.fail();
    }

    if rec_number < 0 {
        tracing::error!("get_desc_field: invalid negative rec_number {}", rec_number);
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    if buffer_length < 0 {
        return crate::api::error::InvalidBufferLengthSnafu {
            length: buffer_length as i64,
        }
        .fail();
    }

    let field = DescField::try_from(field_identifier)?;
    let access = desc_from_handle(desc_handle)?;

    if field == DescField::AllocType {
        let alloc_type: sql::SmallInt = match &access {
            DescriptorAccess::Implicit { .. } => 1, // SQL_DESC_ALLOC_AUTO
            DescriptorAccess::Explicit { .. } => 2, // SQL_DESC_ALLOC_USER
        };
        unsafe {
            std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, alloc_type);
        }
        return Ok(());
    }

    match access {
        DescriptorAccess::Implicit { guard, kind } => {
            let inner = guard.inner.lock();
            if inner.state.as_ref().is_need_data() {
                return crate::api::error::InvalidDuringDaeSnafu.fail();
            }
            match kind {
                DescriptorKind::Ard => get_ard_field(&inner.ard, rec_number, field, value_ptr),
                DescriptorKind::Ird => get_ird_field::<E>(
                    &inner.ird,
                    rec_number,
                    field,
                    value_ptr,
                    buffer_length,
                    string_length_ptr,
                    &guard,
                    &inner.state,
                    warnings,
                ),
                DescriptorKind::Apd => get_apd_field(&inner.apd, rec_number, field, value_ptr),
                DescriptorKind::Ipd => get_ipd_field::<E>(
                    &inner.ipd,
                    rec_number,
                    field,
                    value_ptr,
                    buffer_length,
                    string_length_ptr,
                    warnings,
                ),
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let desc = desc.lock();
            get_ard_field(&desc, rec_number, field, value_ptr)
        }
    }
}

fn get_ard_field(
    desc: &crate::api::ArdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    if rec_number == 0 {
        match field {
            DescField::Count => {
                let count = desc.desc_count();
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        count as sql::SmallInt,
                    );
                }
                Ok(())
            }
            DescField::ArraySize => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::ULen,
                        desc.array_size as sql::ULen,
                    );
                }
                Ok(())
            }
            DescField::BindType => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::ULen,
                        desc.bind_type as sql::ULen,
                    );
                }
                Ok(())
            }
            DescField::BindOffsetPtr => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut *mut sql::Len,
                        desc.bind_offset_ptr,
                    );
                }
                Ok(())
            }
            DescField::ArrayStatusPtr => {
                // SQL_DESC_ARRAY_STATUS_PTR — the array operation pointer
                // (SQL_ATTR_ROW_OPERATION_PTR on an ARD, or SQL_ATTR_PARAM_OPERATION_PTR
                // when an explicit descriptor is used as an APD). Explicit descriptors
                // always route here, so this is the read path for both.
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut *mut u16, desc.array_status_ptr);
                }
                Ok(())
            }
            _ => {
                tracing::warn!("get_desc_field: unsupported ARD header field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    } else {
        if !is_valid_ard_record_field(field) {
            return crate::api::error::InvalidDescriptorFieldIdSnafu {
                field_id: field as i16,
            }
            .fail();
        }

        let column_number = rec_number as u16;
        let binding = match desc.bindings.get(&column_number) {
            Some(b) => b,
            None => {
                tracing::debug!(
                    "get_desc_field: no binding for record {}, returning SQL_NO_DATA",
                    rec_number
                );
                return crate::api::error::NoMoreDataSnafu.fail();
            }
        };

        match field {
            DescField::ConciseType => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        binding.target_type as sql::SmallInt,
                    );
                }
                Ok(())
            }
            DescField::Type => {
                let concise = binding.target_type as sql::SmallInt;
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        verbose_type_from_concise(concise),
                    );
                }
                Ok(())
            }
            DescField::DatetimeIntervalCode => {
                let concise = binding.target_type as sql::SmallInt;
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        datetime_interval_code(concise),
                    );
                }
                Ok(())
            }
            DescField::Precision => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        binding
                            .precision
                            .unwrap_or_else(|| binding.target_type.default_desc_precision()),
                    );
                }
                Ok(())
            }
            DescField::Scale => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        binding.scale.unwrap_or(0),
                    );
                }
                Ok(())
            }
            DescField::OctetLength => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::Len, binding.buffer_length);
                }
                Ok(())
            }
            DescField::DataPtr => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::Pointer,
                        binding.target_value_ptr,
                    );
                }
                Ok(())
            }
            DescField::IndicatorPtr => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut *mut sql::Len,
                        binding.indicator_ptr,
                    );
                }
                Ok(())
            }
            DescField::OctetLengthPtr => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut *mut sql::Len,
                        binding.octet_length_ptr,
                    );
                }
                Ok(())
            }
            DescField::DatetimeIntervalPrecision => {
                let dip = binding.datetime_interval_precision.unwrap_or(2);
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, dip);
                }
                Ok(())
            }
            DescField::Length => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::ULen, binding.length);
                }
                Ok(())
            }
            _ => {
                tracing::warn!("get_desc_field: unsupported ARD record field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn get_ird_field<E: OdbcEncoding>(
    desc: &crate::api::IrdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
    buffer_length: sql::Integer,
    string_length_ptr: *mut sql::Integer,
    guard: &HandleGuard<Statement>,
    state: &State<StatementState>,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    let schema = match state.as_ref() {
        StatementState::Prepared { schema } => schema.clone(),
        StatementState::QueryExecuted { reader, .. } => reader.schema(),
        StatementState::Fetching { record_batch, .. } => record_batch.schema(),
        _ => return AssociatedStatementNotPreparedSnafu.fail(),
    };

    if rec_number == 0 {
        match field {
            DescField::Count => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, desc.desc_count);
                }
                Ok(())
            }
            DescField::ArrayStatusPtr => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut *mut u16, desc.array_status_ptr);
                }
                Ok(())
            }
            DescField::RowsProcessedPtr => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut *mut sql::ULen,
                        desc.rows_processed_ptr,
                    );
                }
                Ok(())
            }
            _ => {
                tracing::warn!("get_desc_field: unsupported IRD header field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    } else {
        let col_idx = (rec_number as usize) - 1;
        if col_idx >= schema.fields().len() {
            return crate::api::error::NoMoreDataSnafu.fail();
        }

        let arrow_field = schema.field(col_idx);
        let dbc = guard.conn()?;
        let numeric_settings = dbc.connection.lock().numeric_settings;

        match compute_ird_field(arrow_field, field, &numeric_settings)? {
            IrdFieldValue::SmallInt(v) => {
                unsafe { std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, v) };
            }
            IrdFieldValue::Integer(v) => {
                unsafe { std::ptr::write_unaligned(value_ptr as *mut sql::Integer, v) };
            }
            IrdFieldValue::Len(v) => {
                unsafe { std::ptr::write_unaligned(value_ptr as *mut sql::Len, v) };
            }
            IrdFieldValue::Str(s) => {
                write_string_bytes_i32::<E>(
                    s,
                    value_ptr as *mut E::Char,
                    buffer_length,
                    string_length_ptr,
                    Some(warnings),
                );
            }
        }
        Ok(())
    }
}

/// Get a descriptor record (composite of multiple fields).
#[allow(clippy::too_many_arguments)]
pub fn get_desc_rec<E: OdbcEncoding>(
    desc_handle: sql::Handle,
    rec_number: sql::SmallInt,
    name: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    if rec_number <= 0 {
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    let access = desc_from_handle(desc_handle)?;

    match access {
        DescriptorAccess::Implicit { guard, kind } => {
            let inner = guard.inner.lock();
            if inner.state.as_ref().is_need_data() {
                return crate::api::error::InvalidDuringDaeSnafu.fail();
            }
            match kind {
                DescriptorKind::Ird => get_ird_rec::<E>(
                    rec_number,
                    name,
                    buffer_length,
                    string_length_ptr,
                    type_ptr,
                    sub_type_ptr,
                    length_ptr,
                    precision_ptr,
                    scale_ptr,
                    nullable_ptr,
                    &guard,
                    &inner.state,
                    warnings,
                ),
                DescriptorKind::Ard => get_ard_rec::<E>(
                    &inner.ard,
                    rec_number,
                    name,
                    buffer_length,
                    string_length_ptr,
                    type_ptr,
                    sub_type_ptr,
                    length_ptr,
                    precision_ptr,
                    scale_ptr,
                    nullable_ptr,
                    warnings,
                ),
                DescriptorKind::Apd => get_apd_rec::<E>(
                    &inner.apd,
                    rec_number,
                    name,
                    buffer_length,
                    string_length_ptr,
                    type_ptr,
                    sub_type_ptr,
                    length_ptr,
                    precision_ptr,
                    scale_ptr,
                    nullable_ptr,
                    warnings,
                ),
                DescriptorKind::Ipd => get_ipd_rec::<E>(
                    &inner.ipd,
                    rec_number,
                    name,
                    buffer_length,
                    string_length_ptr,
                    type_ptr,
                    sub_type_ptr,
                    length_ptr,
                    precision_ptr,
                    scale_ptr,
                    nullable_ptr,
                    warnings,
                ),
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let desc = desc.lock();
            get_ard_rec::<E>(
                &desc,
                rec_number,
                name,
                buffer_length,
                string_length_ptr,
                type_ptr,
                sub_type_ptr,
                length_ptr,
                precision_ptr,
                scale_ptr,
                nullable_ptr,
                warnings,
            )
        }
    }
}

struct DescRecValues<'a> {
    name: &'a str,
    type_value: sql::SmallInt,
    concise_type: sql::SmallInt,
    octet_length: sql::Len,
    precision: sql::SmallInt,
    scale: sql::SmallInt,
    nullable: sql::SmallInt,
}

#[allow(clippy::too_many_arguments)]
fn write_desc_rec<E: OdbcEncoding>(
    values: &DescRecValues<'_>,
    name_buf: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) {
    if !name_buf.is_null() || !string_length_ptr.is_null() {
        write_string_chars::<E>(
            values.name,
            name_buf,
            buffer_length,
            string_length_ptr,
            Some(warnings),
        );
    }
    if !type_ptr.is_null() {
        unsafe { std::ptr::write_unaligned(type_ptr, values.type_value) };
    }
    if !sub_type_ptr.is_null() {
        unsafe {
            std::ptr::write_unaligned(sub_type_ptr, datetime_interval_code(values.concise_type))
        };
    }
    if !length_ptr.is_null() {
        unsafe { std::ptr::write_unaligned(length_ptr, values.octet_length) };
    }
    if !precision_ptr.is_null() {
        unsafe { std::ptr::write_unaligned(precision_ptr, values.precision) };
    }
    if !scale_ptr.is_null() {
        unsafe { std::ptr::write_unaligned(scale_ptr, values.scale) };
    }
    if !nullable_ptr.is_null() {
        unsafe { std::ptr::write_unaligned(nullable_ptr, values.nullable) };
    }
}

#[allow(clippy::too_many_arguments)]
fn get_ird_rec<E: OdbcEncoding>(
    rec_number: sql::SmallInt,
    name: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    guard: &HandleGuard<Statement>,
    state: &State<StatementState>,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    let schema = match state.as_ref() {
        StatementState::Prepared { schema } => schema.clone(),
        StatementState::QueryExecuted { reader, .. } => reader.schema(),
        StatementState::Fetching { record_batch, .. } => record_batch.schema(),
        _ => return AssociatedStatementNotPreparedSnafu.fail(),
    };

    let col_idx = (rec_number as usize) - 1;
    if col_idx >= schema.fields().len() {
        return crate::api::error::NoMoreDataSnafu.fail();
    }

    let arrow_field = schema.field(col_idx);
    let dbc = guard.conn()?;
    let numeric_settings = dbc.connection.lock().numeric_settings;

    let values = DescRecValues {
        name: compute_ird_name(arrow_field),
        type_value: compute_ird_verbose_type(arrow_field, &numeric_settings)?,
        concise_type: compute_ird_concise_type(arrow_field, &numeric_settings)?,
        octet_length: compute_ird_octet_length(arrow_field, &numeric_settings)?,
        precision: compute_ird_precision(arrow_field, &numeric_settings)?,
        scale: compute_ird_scale(arrow_field, &numeric_settings)?,
        nullable: compute_ird_nullable(arrow_field),
    };
    write_desc_rec::<E>(
        &values,
        name,
        buffer_length,
        string_length_ptr,
        type_ptr,
        sub_type_ptr,
        length_ptr,
        precision_ptr,
        scale_ptr,
        nullable_ptr,
        warnings,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn get_ard_rec<E: OdbcEncoding>(
    desc: &crate::api::ArdDescriptor,
    rec_number: sql::SmallInt,
    name: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    let binding = desc.bindings.get(&(rec_number as u16)).ok_or_else(|| {
        crate::api::error::OdbcError::NoMoreData {
            location: snafu::location!(),
        }
    })?;

    let concise_type = binding.target_type as sql::SmallInt;
    let values = DescRecValues {
        name: "",
        type_value: concise_type,
        concise_type,
        octet_length: binding.buffer_length,
        precision: binding
            .precision
            .unwrap_or_else(|| binding.target_type.default_desc_precision()),
        scale: binding.scale.unwrap_or(0),
        nullable: 0,
    };
    write_desc_rec::<E>(
        &values,
        name,
        buffer_length,
        string_length_ptr,
        type_ptr,
        sub_type_ptr,
        length_ptr,
        precision_ptr,
        scale_ptr,
        nullable_ptr,
        warnings,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn get_apd_rec<E: OdbcEncoding>(
    desc: &crate::api::ApdDescriptor,
    rec_number: sql::SmallInt,
    name: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    let record = desc.records.get(&(rec_number as u16)).ok_or_else(|| {
        crate::api::error::OdbcError::NoMoreData {
            location: snafu::location!(),
        }
    })?;

    let concise_type = record.value_type as sql::SmallInt;
    let values = DescRecValues {
        name: "",
        type_value: concise_type,
        concise_type,
        octet_length: record.buffer_length,
        precision: record.precision_or_default(),
        scale: record.scale.unwrap_or(0),
        nullable: 0,
    };
    write_desc_rec::<E>(
        &values,
        name,
        buffer_length,
        string_length_ptr,
        type_ptr,
        sub_type_ptr,
        length_ptr,
        precision_ptr,
        scale_ptr,
        nullable_ptr,
        warnings,
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn get_ipd_rec<E: OdbcEncoding>(
    desc: &crate::api::IpdDescriptor,
    rec_number: sql::SmallInt,
    name: *mut E::Char,
    buffer_length: sql::SmallInt,
    string_length_ptr: *mut sql::SmallInt,
    type_ptr: *mut sql::SmallInt,
    sub_type_ptr: *mut sql::SmallInt,
    length_ptr: *mut sql::Len,
    precision_ptr: *mut sql::SmallInt,
    scale_ptr: *mut sql::SmallInt,
    nullable_ptr: *mut sql::SmallInt,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    let record = desc.records.get(&(rec_number as u16)).ok_or_else(|| {
        crate::api::error::OdbcError::NoMoreData {
            location: snafu::location!(),
        }
    })?;

    let concise_type = record.sql_data_type.0;
    let precision = if record.column_size <= i16::MAX as sql::ULen {
        record.column_size as sql::SmallInt
    } else {
        i16::MAX
    };
    let values = DescRecValues {
        name: "",
        type_value: concise_type,
        concise_type,
        octet_length: ipd_octet_length(record.sql_data_type, record.column_size),
        precision,
        scale: record.decimal_digits,
        nullable: record.nullable,
    };
    write_desc_rec::<E>(
        &values,
        name,
        buffer_length,
        string_length_ptr,
        type_ptr,
        sub_type_ptr,
        length_ptr,
        precision_ptr,
        scale_ptr,
        nullable_ptr,
        warnings,
    );
    Ok(())
}

fn datetime_interval_code(concise_type: sql::SmallInt) -> sql::SmallInt {
    match sql::SqlDataType(concise_type) {
        sql::SqlDataType::DATE => 1,      // SQL_CODE_DATE
        sql::SqlDataType::TIME => 2,      // SQL_CODE_TIME
        sql::SqlDataType::TIMESTAMP => 3, // SQL_CODE_TIMESTAMP
        _ => 0,
    }
}

/// Inverse of [`datetime_interval_code`]: for a `SQL_DESC_TYPE` of
/// `SQL_DATETIME`, `SQLSetDescRec`'s `SubType` argument carries the
/// `SQL_DESC_DATETIME_INTERVAL_CODE`, which selects the concise datetime type
/// the driver stores internally. Returns `None` for a code the driver does not
/// model (mirrors `datetime_interval_code`, which only covers date/time/timestamp).
fn concise_datetime_type(sub_type: sql::SmallInt) -> Option<sql::SmallInt> {
    match sub_type {
        1 => Some(sql::SqlDataType::DATE.0), // SQL_CODE_DATE      -> SQL_TYPE_DATE
        2 => Some(sql::SqlDataType::TIME.0), // SQL_CODE_TIME      -> SQL_TYPE_TIME
        3 => Some(sql::SqlDataType::TIMESTAMP.0), // SQL_CODE_TIMESTAMP -> SQL_TYPE_TIMESTAMP
        _ => None,
    }
}

fn verbose_type_from_concise(concise_type: sql::SmallInt) -> sql::SmallInt {
    if datetime_interval_code(concise_type) != 0 {
        9 // SQL_DATETIME
    } else {
        concise_type
    }
}

fn ipd_octet_length(sql_type: sql::SqlDataType, column_size: sql::ULen) -> sql::Len {
    match sql_type {
        sql::SqlDataType::EXT_BIT => 1,
        sql::SqlDataType::EXT_TINY_INT => 1,
        sql::SqlDataType::SMALLINT => 2,
        sql::SqlDataType::INTEGER => 4,
        sql::SqlDataType::EXT_BIG_INT => 8,
        sql::SqlDataType::REAL => 4,
        sql::SqlDataType::FLOAT | sql::SqlDataType::DOUBLE => 8,
        sql::SqlDataType::DATE => 6,       // sizeof(SQL_DATE_STRUCT)
        sql::SqlDataType::TIME => 6,       // sizeof(SQL_TIME_STRUCT)
        sql::SqlDataType::TIMESTAMP => 16, // sizeof(SQL_TIMESTAMP_STRUCT)
        _ => column_size as sql::Len,
    }
}

/// Set a descriptor field value
pub fn set_desc_field<E: OdbcEncoding>(
    desc_handle: sql::Handle,
    rec_number: sql::SmallInt,
    field_identifier: sql::SmallInt,
    value_ptr: sql::Pointer,
    buffer_length: sql::Integer,
) -> OdbcResult<()> {
    tracing::debug!(
        "set_desc_field: desc_handle={:?}, rec_number={}, field_identifier={}",
        desc_handle,
        rec_number,
        field_identifier
    );

    if rec_number < 0 {
        tracing::error!("set_desc_field: invalid negative rec_number {}", rec_number);
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    let field = DescField::try_from(field_identifier)?;

    if field == DescField::AllocType {
        return crate::api::error::InvalidDescriptorFieldIdSnafu {
            field_id: field_identifier,
        }
        .fail();
    }

    let access = desc_from_handle(desc_handle)?;

    match access {
        DescriptorAccess::Implicit { guard, kind } => {
            let mut inner = guard.inner.lock();
            if inner.state.as_ref().is_need_data() {
                return crate::api::error::InvalidDuringDaeSnafu.fail();
            }
            match kind {
                DescriptorKind::Ard => set_ard_field(&mut inner.ard, rec_number, field, value_ptr),
                DescriptorKind::Ird => set_ird_field(&mut inner.ird, rec_number, field, value_ptr),
                DescriptorKind::Apd => set_apd_field(&mut inner.apd, rec_number, field, value_ptr),
                DescriptorKind::Ipd => {
                    set_ipd_field::<E>(&mut inner.ipd, rec_number, field, value_ptr, buffer_length)
                }
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let mut desc = desc.lock();
            set_explicit_field(&mut desc, rec_number, field, value_ptr)
        }
    }
}

fn set_explicit_field(
    desc: &mut crate::api::ArdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    set_ard_field(desc, rec_number, field, value_ptr)?;
    if matches!(field, DescField::Type | DescField::ConciseType)
        && let Some(binding) = desc.bindings.get_mut(&(rec_number as u16))
    {
        binding.precision = None;
        binding.scale = None;
    }
    Ok(())
}

fn set_ard_field(
    desc: &mut crate::api::ArdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    if rec_number == 0 {
        match field {
            DescField::Count => {
                let count = value_ptr as sql::SmallInt;
                if count < 0 {
                    tracing::error!("set_desc_field: invalid negative count {}", count);
                    return crate::api::error::InvalidDescriptorIndexSnafu { number: count }.fail();
                }
                desc.set_desc_count(count);
                Ok(())
            }
            DescField::ArraySize => {
                let size = value_ptr as usize;
                tracing::debug!("set_desc_field: ARD ArraySize = {}", size);
                if size == 0 {
                    tracing::error!(
                        "set_desc_field: invalid ARD ArraySize {}, must be >= 1",
                        size
                    );
                    return crate::api::error::InvalidDescriptorIndexSnafu { number: 0i16 }.fail();
                }
                desc.array_size = size;
                Ok(())
            }
            DescField::BindType => {
                let bind_type = value_ptr as usize;
                tracing::debug!("set_desc_field: ARD BindType = {}", bind_type);
                desc.bind_type = bind_type;
                Ok(())
            }
            DescField::BindOffsetPtr => {
                let ptr = value_ptr as *mut sql::Len;
                tracing::debug!("set_desc_field: ARD BindOffsetPtr = {:?}", ptr);
                desc.bind_offset_ptr = ptr;
                Ok(())
            }
            DescField::ArrayStatusPtr => {
                // SQL_DESC_ARRAY_STATUS_PTR — array operation pointer
                // (SQL_ATTR_ROW_OPERATION_PTR on an ARD, or SQL_ATTR_PARAM_OPERATION_PTR
                // when an explicit descriptor is used as an APD). Explicit descriptors
                // always route here, so this is the write path for both.
                let ptr = value_ptr as *mut u16;
                tracing::debug!("set_desc_field: ARD ArrayStatusPtr = {:?}", ptr);
                desc.array_status_ptr = ptr;
                Ok(())
            }
            _ => {
                tracing::warn!("set_desc_field: unsupported ARD header field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    } else {
        let column_number = rec_number as u16;

        // Per ODBC, setting any field on a bound ARD record other than the
        // deferred pointer fields (DATA_PTR, OCTET_LENGTH_PTR, INDICATOR_PTR)
        // runs a consistency check that unbinds the record — SQL_DESC_DATA_PTR
        // is reset to a null pointer. Only applied when the set succeeds.
        let is_deferred = matches!(
            field,
            DescField::DataPtr | DescField::OctetLengthPtr | DescField::IndicatorPtr
        );

        let result = match field {
            DescField::Type | DescField::ConciseType => {
                let raw = value_ptr as i16;
                let c_type = CDataType::try_from(raw)?;
                tracing::debug!(
                    "set_desc_field: setting target_type={c_type:?} on record {column_number}",
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.target_type = c_type;
                Ok(())
            }
            DescField::Precision => {
                let precision = value_ptr as i16;
                if !(0..=38).contains(&precision) {
                    tracing::error!(
                        "set_desc_field: precision {precision} out of valid range 0..=38"
                    );
                    return crate::api::error::InvalidPrecisionOrScaleSnafu {
                        reason: format!(
                            "SQL_DESC_PRECISION value {precision} is out of valid range (0-38)"
                        ),
                    }
                    .fail();
                }
                tracing::debug!(
                    "set_desc_field: setting precision={precision} on record {column_number}"
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.precision = Some(precision);
                Ok(())
            }
            DescField::Scale => {
                let scale = value_ptr as i16;
                if scale < i8::MIN as i16 || scale > i8::MAX as i16 {
                    tracing::error!("set_desc_field: scale {scale} out of valid range for i8");
                    return crate::api::error::InvalidPrecisionOrScaleSnafu {
                        reason: format!(
                            "SQL_DESC_SCALE value {scale} is out of valid range ({min}..={max})",
                            min = i8::MIN,
                            max = i8::MAX,
                        ),
                    }
                    .fail();
                }
                tracing::debug!("set_desc_field: setting scale={scale} on record {column_number}");
                let binding = desc.bindings.entry(column_number).or_default();
                binding.scale = Some(scale);
                Ok(())
            }
            DescField::DataPtr => {
                tracing::debug!("set_desc_field: setting data_ptr on record {column_number}");
                let binding = desc.bindings.entry(column_number).or_default();
                binding.target_value_ptr = value_ptr;
                Ok(())
            }
            DescField::OctetLength => {
                let length = value_ptr as sql::Len;
                tracing::debug!(
                    "set_desc_field: setting buffer_length={length} on record {column_number}"
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.buffer_length = length;
                Ok(())
            }
            DescField::IndicatorPtr => {
                let ptr = value_ptr as *mut sql::Len;
                tracing::debug!("set_desc_field: setting indicator_ptr on record {column_number}");
                let binding = desc.bindings.entry(column_number).or_default();
                binding.indicator_ptr = ptr;
                Ok(())
            }
            DescField::OctetLengthPtr => {
                let ptr = value_ptr as *mut sql::Len;
                tracing::debug!(
                    "set_desc_field: setting octet_length_ptr on record {column_number}"
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.octet_length_ptr = ptr;
                Ok(())
            }
            DescField::DatetimeIntervalPrecision => {
                let dip = value_ptr as i16;
                if !(0..=9).contains(&dip) {
                    tracing::error!(
                        "set_desc_field: datetime_interval_precision {dip} out of valid range 0..=9"
                    );
                    return crate::api::error::InvalidPrecisionOrScaleSnafu {
                        reason: format!(
                            "SQL_DESC_DATETIME_INTERVAL_PRECISION value {dip} is out of valid range (0-9)"
                        ),
                    }
                    .fail();
                }
                tracing::debug!(
                    "set_desc_field: setting datetime_interval_precision={dip} on record {column_number}"
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.datetime_interval_precision = Some(dip);
                Ok(())
            }
            DescField::Length => {
                let length = value_ptr as sql::ULen;
                tracing::debug!(
                    "set_desc_field: setting length={length} on record {column_number}"
                );
                let binding = desc.bindings.entry(column_number).or_default();
                binding.length = length;
                Ok(())
            }
            _ => {
                tracing::warn!("set_desc_field: unsupported ARD record field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        };

        if result.is_ok()
            && !is_deferred
            && let Some(binding) = desc.bindings.get_mut(&column_number)
        {
            binding.target_value_ptr = std::ptr::null_mut();
        }
        result
    }
}

fn set_ird_field(
    desc: &mut crate::api::IrdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    if rec_number == 0 {
        match field {
            DescField::ArrayStatusPtr => {
                let ptr = value_ptr as *mut u16;
                tracing::debug!("set_desc_field: IRD ArrayStatusPtr = {:?}", ptr);
                desc.array_status_ptr = ptr;
                Ok(())
            }
            DescField::RowsProcessedPtr => {
                let ptr = value_ptr as *mut sql::ULen;
                tracing::debug!("set_desc_field: IRD RowsProcessedPtr = {:?}", ptr);
                desc.rows_processed_ptr = ptr;
                Ok(())
            }
            _ => {
                tracing::warn!("set_desc_field: IRD header field {:?} is read-only", field);
                crate::api::error::CannotModifyIrdSnafu.fail()
            }
        }
    } else {
        tracing::warn!(
            "set_desc_field: IRD record fields are read-only (rec={})",
            rec_number
        );
        crate::api::error::CannotModifyIrdSnafu.fail()
    }
}

// =============================================================================
// APD — Application Parameter Descriptor
// =============================================================================

fn get_apd_field(
    desc: &crate::api::ApdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    // Per ODBC spec: "If the FieldIdentifier argument indicates a header field,
    // RecNumber is ignored." Handle header fields first regardless of rec_number.
    match field {
        DescField::Count => {
            let count = desc.desc_count();
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, count as sql::SmallInt);
            }
            return Ok(());
        }
        DescField::ArraySize => {
            unsafe {
                std::ptr::write_unaligned(
                    value_ptr as *mut sql::ULen,
                    desc.array_size as sql::ULen,
                );
            }
            return Ok(());
        }
        DescField::BindType => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut sql::ULen, desc.bind_type);
            }
            return Ok(());
        }
        DescField::BindOffsetPtr => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut *mut sql::Len, desc.bind_offset_ptr);
            }
            return Ok(());
        }
        DescField::ArrayStatusPtr => {
            // SQL_ATTR_PARAM_OPERATION_PTR — per-set PROCEED/IGNORE array.
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut *mut u16, desc.array_status_ptr);
            }
            return Ok(());
        }
        _ => {}
    }

    if rec_number == 0 {
        tracing::warn!(
            "get_desc_field: unsupported APD field {:?} for record 0",
            field
        );
        return crate::api::error::InvalidDescriptorFieldIdSnafu {
            field_id: field as i16,
        }
        .fail();
    }

    let param_number = rec_number as u16;
    let record = match desc.records.get(&param_number) {
        Some(r) => r,
        None => return crate::api::error::NoMoreDataSnafu.fail(),
    };

    match field {
        DescField::Type | DescField::ConciseType => {
            unsafe {
                std::ptr::write_unaligned(
                    value_ptr as *mut sql::SmallInt,
                    record.value_type as sql::SmallInt,
                );
            }
            Ok(())
        }
        DescField::DataPtr => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut sql::Pointer, record.data_ptr);
            }
            Ok(())
        }
        DescField::OctetLength => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut sql::Len, record.buffer_length);
            }
            Ok(())
        }
        DescField::IndicatorPtr => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut *mut sql::Len, record.indicator_ptr);
            }
            Ok(())
        }
        DescField::OctetLengthPtr => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut *mut sql::Len, record.octet_length_ptr);
            }
            Ok(())
        }
        DescField::Precision => {
            unsafe {
                std::ptr::write_unaligned(
                    value_ptr as *mut sql::SmallInt,
                    record.precision_or_default(),
                );
            }
            Ok(())
        }
        DescField::Scale => {
            unsafe {
                std::ptr::write_unaligned(
                    value_ptr as *mut sql::SmallInt,
                    record.scale.unwrap_or(0),
                );
            }
            Ok(())
        }
        _ => {
            tracing::warn!("get_desc_field: unsupported APD record field {:?}", field);
            crate::api::error::InvalidDescriptorFieldIdSnafu {
                field_id: field as i16,
            }
            .fail()
        }
    }
}

fn set_apd_field(
    desc: &mut crate::api::ApdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
) -> OdbcResult<()> {
    if rec_number == 0 {
        match field {
            DescField::Count => {
                let count = value_ptr as sql::SmallInt;
                if count < 0 {
                    return crate::api::error::InvalidDescriptorIndexSnafu { number: count }.fail();
                }
                if count == 0 {
                    desc.clear();
                } else {
                    desc.records.retain(|&k, _| k <= count as u16);
                }
                Ok(())
            }
            DescField::ArraySize => {
                let size = value_ptr as usize;
                if size == 0 {
                    return crate::api::error::InvalidDescriptorIndexSnafu { number: 0i16 }.fail();
                }
                desc.array_size = size;
                Ok(())
            }
            DescField::BindType => {
                desc.bind_type = value_ptr as usize;
                Ok(())
            }
            DescField::BindOffsetPtr => {
                desc.bind_offset_ptr = value_ptr as *mut sql::Len;
                Ok(())
            }
            DescField::ArrayStatusPtr => {
                // SQL_ATTR_PARAM_OPERATION_PTR — per-set PROCEED/IGNORE array.
                desc.array_status_ptr = value_ptr as *mut u16;
                Ok(())
            }
            _ => {
                tracing::warn!("set_desc_field: unsupported APD header field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    } else {
        let param_number = rec_number as u16;
        let is_interval = desc
            .records
            .get(&param_number)
            .is_some_and(|record| record.value_type.is_interval());

        match field {
            DescField::Type | DescField::ConciseType => {
                let raw = value_ptr as i16;
                let c_type = CDataType::try_from(raw).map_err(|unknown| {
                    tracing::error!("set_desc_field: unknown C data type discriminant {unknown}");
                    crate::api::error::OdbcError::InvalidApplicationBufferType {
                        location: snafu::location!(),
                    }
                })?;
                let record = desc.records.entry(param_number).or_default();
                record.value_type = c_type;
                record.precision = None;
                record.scale = None;
                Ok(())
            }
            // Interval fractions are always read as microseconds. Accepting
            // another precision would change the value without an error.
            DescField::Precision if !is_interval => {
                let record = desc.records.entry(param_number).or_default();
                record.precision = Some(value_ptr as i16);
                Ok(())
            }
            DescField::Scale => {
                let record = desc.records.entry(param_number).or_default();
                record.scale = Some(value_ptr as i16);
                Ok(())
            }
            DescField::DataPtr => {
                let record = desc.records.entry(param_number).or_default();
                record.data_ptr = value_ptr;
                Ok(())
            }
            DescField::OctetLength => {
                let record = desc.records.entry(param_number).or_default();
                record.buffer_length = value_ptr as sql::Len;
                Ok(())
            }
            DescField::IndicatorPtr => {
                let record = desc.records.entry(param_number).or_default();
                record.indicator_ptr = value_ptr as *mut sql::Len;
                Ok(())
            }
            DescField::OctetLengthPtr => {
                let record = desc.records.entry(param_number).or_default();
                record.octet_length_ptr = value_ptr as *mut sql::Len;
                Ok(())
            }
            _ => {
                tracing::warn!("set_desc_field: unsupported APD record field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    }
}

// =============================================================================
// IPD — Implementation Parameter Descriptor
// =============================================================================

fn get_ipd_field<E: OdbcEncoding>(
    desc: &crate::api::IpdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
    buffer_length: sql::Integer,
    string_length_ptr: *mut sql::Integer,
    warnings: &mut Warnings,
) -> OdbcResult<()> {
    // Per ODBC spec: header fields ignore RecNumber.
    match field {
        DescField::Count => {
            let count = desc.desc_count();
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, count as sql::SmallInt);
            }
            return Ok(());
        }
        DescField::ArrayStatusPtr => {
            unsafe {
                std::ptr::write_unaligned(value_ptr as *mut *mut u16, desc.array_status_ptr);
            }
            return Ok(());
        }
        DescField::RowsProcessedPtr => {
            unsafe {
                std::ptr::write_unaligned(
                    value_ptr as *mut *mut sql::ULen,
                    desc.rows_processed_ptr,
                );
            }
            return Ok(());
        }
        _ => {}
    }

    if rec_number == 0 {
        tracing::warn!(
            "get_desc_field: unsupported IPD field {:?} for record 0",
            field
        );
        return crate::api::error::InvalidRecordNumberSnafu { number: 0i16 }.fail();
    }

    {
        let param_number = rec_number as u16;
        let record = match desc.records.get(&param_number) {
            Some(r) => r,
            None => return crate::api::error::NoMoreDataSnafu.fail(),
        };

        match field {
            DescField::Type | DescField::ConciseType => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        record.sql_data_type.0,
                    );
                }
                Ok(())
            }
            DescField::Precision => {
                let precision = if record.column_size <= i16::MAX as sql::ULen {
                    record.column_size as sql::SmallInt
                } else {
                    i16::MAX
                };
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, precision);
                }
                Ok(())
            }
            DescField::Length => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::ULen, record.column_size);
                }
                Ok(())
            }
            DescField::Scale => {
                unsafe {
                    std::ptr::write_unaligned(
                        value_ptr as *mut sql::SmallInt,
                        record.decimal_digits,
                    );
                }
                Ok(())
            }
            DescField::ParameterType => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, record.direction);
                }
                Ok(())
            }
            DescField::Nullable => {
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, record.nullable);
                }
                Ok(())
            }
            DescField::Name => {
                // SQL_DESC_NAME — the app-set parameter name, or empty string
                // when unnamed. Byte-length semantics, encoding per the C API.
                let name = record.name.as_deref().unwrap_or("");
                write_string_bytes_i32::<E>(
                    name,
                    value_ptr as *mut E::Char,
                    buffer_length,
                    string_length_ptr,
                    Some(warnings),
                );
                Ok(())
            }
            DescField::Unnamed => {
                // SQL_NAMED (0) when a name has been set, else SQL_UNNAMED (1).
                let unnamed: sql::SmallInt = if record.name.is_some() { 0 } else { 1 };
                unsafe {
                    std::ptr::write_unaligned(value_ptr as *mut sql::SmallInt, unnamed);
                }
                Ok(())
            }
            _ => {
                tracing::warn!("get_desc_field: unsupported IPD record field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    }
}

fn set_ipd_field<E: OdbcEncoding>(
    desc: &mut crate::api::IpdDescriptor,
    rec_number: sql::SmallInt,
    field: DescField,
    value_ptr: sql::Pointer,
    buffer_length: sql::Integer,
) -> OdbcResult<()> {
    if rec_number == 0 {
        match field {
            DescField::ArrayStatusPtr => {
                desc.array_status_ptr = value_ptr as *mut u16;
                Ok(())
            }
            DescField::RowsProcessedPtr => {
                desc.rows_processed_ptr = value_ptr as *mut sql::ULen;
                Ok(())
            }
            // Record fields require a 1-based record number; RecNumber 0 → 07009.
            _ => {
                tracing::warn!(
                    "set_desc_field: IPD record field {:?} requires RecNumber >= 1",
                    field
                );
                crate::api::error::InvalidDescriptorIndexSnafu { number: 0i16 }.fail()
            }
        }
    } else {
        let param_number = rec_number as u16;
        let record = desc.records.entry(param_number).or_default();

        match field {
            DescField::Type | DescField::ConciseType => {
                let raw_type = value_ptr as i16;
                crate::api::SqlType::try_from(raw_type)?;
                record.sql_data_type = sql::SqlDataType(raw_type);
                Ok(())
            }
            DescField::Precision | DescField::Length => {
                // SQL_DESC_PRECISION and SQL_DESC_LENGTH both express the column
                // size for an IPD record.  For numeric types the application uses
                // SQL_DESC_PRECISION; for character/binary types it uses
                // SQL_DESC_LENGTH — both land in `column_size`.
                record.column_size = value_ptr as sql::ULen;
                Ok(())
            }
            DescField::Scale => {
                record.decimal_digits = value_ptr as sql::SmallInt;
                Ok(())
            }
            DescField::ParameterType => {
                // `ParamDirection::try_from` rejects out-of-range values with
                // `InvalidParameterType` (HY105).
                let direction = value_ptr as sql::SmallInt;
                crate::api::ParamDirection::try_from(direction)?;
                record.direction = direction;
                Ok(())
            }
            DescField::Nullable => {
                record.nullable = value_ptr as sql::SmallInt;
                Ok(())
            }
            DescField::Name => {
                // SQL_DESC_NAME is a character field; `read_string` decodes per
                // the C API's encoding and rejects a negative BufferLength that
                // isn't SQL_NTS with HY090.
                let name = E::read_string(value_ptr as *const E::Char, buffer_length)?;
                tracing::debug!("set_desc_field: IPD param {param_number} name={name:?}");
                record.name = Some(name);
                Ok(())
            }
            DescField::Unnamed => {
                // Applications may only set SQL_DESC_UNNAMED to SQL_UNNAMED (1),
                // which clears the name; SQL_NAMED (0) is driver-owned → HY092.
                const SQL_UNNAMED: sql::SmallInt = 1;
                let value = value_ptr as sql::SmallInt;
                if value == SQL_UNNAMED {
                    record.name = None;
                    Ok(())
                } else {
                    crate::api::error::CannotSetUnnamedToNamedSnafu.fail()
                }
            }
            _ => {
                tracing::warn!("set_desc_field: unsupported IPD record field {:?}", field);
                crate::api::error::InvalidDescriptorFieldIdSnafu {
                    field_id: field as i16,
                }
                .fail()
            }
        }
    }
}

fn is_valid_ard_record_field(field: DescField) -> bool {
    matches!(
        field,
        DescField::Type
            | DescField::ConciseType
            | DescField::OctetLength
            | DescField::Length
            | DescField::DataPtr
            | DescField::IndicatorPtr
            | DescField::OctetLengthPtr
            | DescField::DatetimeIntervalPrecision
            | DescField::DatetimeIntervalCode
            | DescField::Precision
            | DescField::Scale
    )
}

// =============================================================================
// SQLSetDescRec
// =============================================================================

#[allow(clippy::too_many_arguments)]
pub fn set_desc_rec(
    desc_handle: sql::Handle,
    rec_number: sql::SmallInt,
    type_: sql::SmallInt,
    sub_type: sql::SmallInt,
    length: sql::Len,
    precision: sql::SmallInt,
    scale: sql::SmallInt,
    data_ptr: sql::Pointer,
    octet_length_ptr: *mut sql::Len,
    indicator_ptr: *mut sql::Len,
) -> OdbcResult<()> {
    tracing::debug!(
        "set_desc_rec: desc_handle={:?}, rec_number={}, type={}, length={}",
        desc_handle,
        rec_number,
        type_,
        length,
    );

    if rec_number < 0 {
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    // Per SQLSetDescRec, when Type is SQL_DATETIME the SubType arg is the
    // SQL_DESC_DATETIME_INTERVAL_CODE; resolve it to the concise datetime type
    // the driver stores (so TYPE/CONCISE_TYPE/DATETIME_INTERVAL_CODE read back
    // correctly), mirroring the CONCISE_TYPE handling in `set_desc_field`.
    const SQL_DATETIME: sql::SmallInt = 9;
    let type_ = if type_ == SQL_DATETIME {
        concise_datetime_type(sub_type).with_context(|| {
            crate::api::error::InconsistentDescriptorInfoSnafu {
                reason: format!("invalid datetime SubType {sub_type} for SQL_DATETIME"),
            }
        })?
    } else {
        type_
    };

    let access = desc_from_handle(desc_handle)?;

    match access {
        DescriptorAccess::Implicit { guard, kind } => {
            let mut inner = guard.inner.lock();
            if inner.state.as_ref().is_need_data() {
                return crate::api::error::InvalidDuringDaeSnafu.fail();
            }
            match kind {
                DescriptorKind::Ard => set_ard_rec(
                    &mut inner.ard,
                    rec_number,
                    type_,
                    length,
                    precision,
                    scale,
                    data_ptr,
                    octet_length_ptr,
                    indicator_ptr,
                ),
                DescriptorKind::Ird => crate::api::error::CannotModifyIrdSnafu.fail(),
                DescriptorKind::Apd => set_apd_rec(
                    &mut inner.apd,
                    rec_number,
                    type_,
                    length,
                    precision,
                    scale,
                    data_ptr,
                    octet_length_ptr,
                    indicator_ptr,
                ),
                DescriptorKind::Ipd => {
                    set_ipd_rec(&mut inner.ipd, rec_number, type_, precision, scale)
                }
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let mut desc = desc.lock();
            set_ard_rec(
                &mut desc,
                rec_number,
                type_,
                length,
                precision,
                scale,
                data_ptr,
                octet_length_ptr,
                indicator_ptr,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn set_ard_rec(
    desc: &mut crate::api::ArdDescriptor,
    rec_number: sql::SmallInt,
    type_: sql::SmallInt,
    length: sql::Len,
    precision: sql::SmallInt,
    scale: sql::SmallInt,
    data_ptr: sql::Pointer,
    octet_length_ptr: *mut sql::Len,
    indicator_ptr: *mut sql::Len,
) -> OdbcResult<()> {
    if rec_number == 0 {
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    let c_type = CDataType::try_from(type_).map_err(|_| {
        crate::api::error::InconsistentDescriptorInfoSnafu {
            reason: format!("invalid C data type {type_}"),
        }
        .build()
    })?;

    let column_number = rec_number as u16;
    let binding = desc.bindings.entry(column_number).or_default();
    binding.target_type = c_type;
    binding.buffer_length = length;
    binding.target_value_ptr = data_ptr;
    binding.octet_length_ptr = octet_length_ptr;
    binding.indicator_ptr = indicator_ptr;
    // SQLSetDescRec sets SQL_DESC_PRECISION / SQL_DESC_SCALE directly — a passed
    // 0 must overwrite any prior value (matches set_ard_field; None stays
    // reserved for "never set").
    binding.precision = Some(precision);
    binding.scale = Some(scale);

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn set_apd_rec(
    desc: &mut crate::api::ApdDescriptor,
    rec_number: sql::SmallInt,
    type_: sql::SmallInt,
    length: sql::Len,
    precision: sql::SmallInt,
    scale: sql::SmallInt,
    data_ptr: sql::Pointer,
    octet_length_ptr: *mut sql::Len,
    indicator_ptr: *mut sql::Len,
) -> OdbcResult<()> {
    if rec_number == 0 {
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    let c_type = CDataType::try_from(type_).map_err(|_| {
        crate::api::error::InconsistentDescriptorInfoSnafu {
            reason: format!("invalid C data type {type_}"),
        }
        .build()
    })?;

    let param_number = rec_number as u16;
    let record = desc.records.entry(param_number).or_default();
    record.value_type = c_type;
    record.buffer_length = length;
    record.data_ptr = data_ptr;
    record.octet_length_ptr = octet_length_ptr;
    record.indicator_ptr = indicator_ptr;
    record.precision = Some(precision);
    record.scale = Some(scale);

    Ok(())
}

fn set_ipd_rec(
    desc: &mut crate::api::IpdDescriptor,
    rec_number: sql::SmallInt,
    type_: sql::SmallInt,
    precision: sql::SmallInt,
    scale: sql::SmallInt,
) -> OdbcResult<()> {
    if rec_number == 0 {
        return crate::api::error::InvalidRecordNumberSnafu { number: rec_number }.fail();
    }

    if let Err(error) = crate::api::SqlType::try_from(type_) {
        return match error {
            crate::api::OdbcError::UnsupportedSqlDataType { .. } => Err(error),
            crate::api::OdbcError::InvalidSqlDataType { .. } => {
                crate::api::error::InconsistentDescriptorInfoSnafu {
                    reason: format!("invalid SQL data type {type_}"),
                }
                .fail()
            }
            other => Err(other),
        };
    }

    let param_number = rec_number as u16;
    let record = desc.records.entry(param_number).or_default();
    record.sql_data_type = sql::SqlDataType(type_);
    record.column_size = precision as sql::ULen;
    record.decimal_digits = scale;

    Ok(())
}

// =============================================================================
// SQLCopyDesc
// =============================================================================

pub fn copy_desc(source_handle: sql::Handle, target_handle: sql::Handle) -> OdbcResult<()> {
    tracing::debug!(
        "copy_desc: source={:?}, target={:?}",
        source_handle,
        target_handle,
    );

    let source_access = desc_from_handle(source_handle)?;

    let source_data = match source_access {
        DescriptorAccess::Implicit { guard, kind } => {
            let inner = guard.inner.lock();
            if inner.state.as_ref().is_need_data() {
                return crate::api::error::InvalidDuringDaeSnafu.fail();
            }
            match kind {
                DescriptorKind::Ard => CopyData::Ard(inner.ard.clone_for_copy()),
                DescriptorKind::Apd => CopyData::Apd(inner.apd.clone_for_copy()),
                DescriptorKind::Ird => {
                    if matches!(inner.state.as_ref(), StatementState::Created) {
                        return crate::api::error::AssociatedStatementNotPreparedSnafu.fail();
                    }
                    return crate::api::error::InconsistentDescriptorInfoSnafu {
                        reason: "cannot copy from implementation row descriptor",
                    }
                    .fail();
                }
                DescriptorKind::Ipd => {
                    return crate::api::error::InconsistentDescriptorInfoSnafu {
                        reason: "cannot copy from implementation parameter descriptor",
                    }
                    .fail();
                }
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let desc = desc.lock();
            CopyData::Ard(desc.clone_for_copy())
        }
    };

    let target_access = desc_from_handle(target_handle)?;

    match target_access {
        DescriptorAccess::Implicit { guard, kind } => {
            let mut inner = guard.inner.lock();
            match kind {
                DescriptorKind::Ard => match source_data {
                    CopyData::Ard(data) => {
                        data.apply_to(&mut inner.ard);
                        Ok(())
                    }
                    CopyData::Apd(data) => {
                        data.apply_to_ard(&mut inner.ard);
                        Ok(())
                    }
                },
                DescriptorKind::Apd => match source_data {
                    CopyData::Apd(data) => {
                        data.apply_to(&mut inner.apd);
                        Ok(())
                    }
                    CopyData::Ard(data) => {
                        data.apply_to_apd(&mut inner.apd);
                        Ok(())
                    }
                },
                DescriptorKind::Ird => crate::api::error::CannotModifyIrdSnafu.fail(),
                DescriptorKind::Ipd => crate::api::error::InconsistentDescriptorInfoSnafu {
                    reason: "cannot copy into implementation parameter descriptor",
                }
                .fail(),
            }
        }
        DescriptorAccess::Explicit { desc } => {
            let mut desc = desc.lock();
            match source_data {
                CopyData::Ard(data) => {
                    data.apply_to(&mut desc);
                    Ok(())
                }
                CopyData::Apd(data) => {
                    data.apply_to_ard(&mut desc);
                    Ok(())
                }
            }
        }
    }
}

enum CopyData {
    Ard(ArdCopyData),
    Apd(ApdCopyData),
}

struct ArdCopyData {
    bindings: std::collections::HashMap<u16, crate::conversion::Binding>,
    array_size: usize,
    bind_type: sql::ULen,
    bind_offset_ptr: *mut sql::Len,
}

impl ArdCopyData {
    fn apply_to(self, target: &mut crate::api::ArdDescriptor) {
        target.bindings = self.bindings;
        target.array_size = self.array_size;
        target.bind_type = self.bind_type;
        target.bind_offset_ptr = self.bind_offset_ptr;
    }

    fn apply_to_apd(self, target: &mut crate::api::ApdDescriptor) {
        target.records.clear();
        for (col, binding) in &self.bindings {
            target
                .records
                .insert(*col, crate::api::types::apd_record_from_binding(binding));
        }
        target.array_size = self.array_size;
        target.bind_type = self.bind_type;
        target.bind_offset_ptr = self.bind_offset_ptr;
    }
}

impl crate::api::ArdDescriptor {
    fn clone_for_copy(&self) -> ArdCopyData {
        ArdCopyData {
            bindings: self.bindings.clone(),
            array_size: self.array_size,
            bind_type: self.bind_type,
            bind_offset_ptr: self.bind_offset_ptr,
        }
    }
}

struct ApdCopyData {
    records: std::collections::HashMap<u16, crate::api::types::ApdRecord>,
    array_size: usize,
    bind_type: sql::ULen,
    bind_offset_ptr: *mut sql::Len,
    array_status_ptr: *mut u16,
}

impl ApdCopyData {
    fn apply_to(self, target: &mut crate::api::ApdDescriptor) {
        target.records = self.records;
        target.array_size = self.array_size;
        target.bind_type = self.bind_type;
        target.bind_offset_ptr = self.bind_offset_ptr;
        target.array_status_ptr = self.array_status_ptr;
    }

    fn apply_to_ard(self, target: &mut crate::api::ArdDescriptor) {
        target.bindings.clear();
        for (col, record) in &self.records {
            target
                .bindings
                .insert(*col, crate::api::types::binding_from_apd_record(record));
        }
        target.array_size = self.array_size;
        target.bind_type = self.bind_type;
        target.bind_offset_ptr = self.bind_offset_ptr;
    }
}

impl crate::api::ApdDescriptor {
    fn clone_for_copy(&self) -> ApdCopyData {
        ApdCopyData {
            records: self.records.clone(),
            array_size: self.array_size,
            bind_type: self.bind_type,
            bind_offset_ptr: self.bind_offset_ptr,
            array_status_ptr: self.array_status_ptr,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::encoding::Narrow;
    use crate::api::handle_allocation::tests::{
        alloc_tracked_dbc, mark_dbc_connected, mark_dbc_disconnected, with_env,
    };
    use crate::api::handle_allocation::{
        alloc_descriptor, alloc_statement, free_connection, free_descriptor, free_statement,
    };
    use crate::api::statement::{bind_parameter, set_stmt_attr};
    use crate::api::{
        ApdDescriptor, ApdRecord, ArdDescriptor, IpdDescriptor, IpdRecord, OdbcError, SqlState,
        StmtAttr, stmt_from_handle,
    };
    use crate::conversion::param_binding::{odbc_bindings_to_csv, odbc_bindings_to_json};

    fn desc_value(value: i16) -> sql::Pointer {
        std::ptr::without_provenance_mut(value as usize)
    }

    fn numeric_with_scale(scale: i8) -> sql::Numeric {
        sql::Numeric {
            precision: 8,
            scale,
            sign: 1,
            val: 1234u128.to_le_bytes(),
        }
    }

    fn numeric_ptr(value: &sql::Numeric) -> sql::Pointer {
        value as *const sql::Numeric as sql::Pointer
    }

    const NUMERIC_SCALE_4: [(DescField, i16); 3] = [
        (DescField::Type, CDataType::Numeric as i16),
        (DescField::Precision, 8),
        (DescField::Scale, 4),
    ];

    fn apd_from_fields(fields: &[(DescField, i16)], value: &sql::Numeric) -> ApdDescriptor {
        let mut apd = ApdDescriptor::new();
        for &(field, field_value) in fields {
            set_apd_field(&mut apd, 1, field, desc_value(field_value)).expect("accepted field");
        }
        set_apd_field(&mut apd, 1, DescField::DataPtr, numeric_ptr(value)).expect("data pointer");
        apd
    }

    fn explicit_from_fields(fields: &[(DescField, i16)], value: &sql::Numeric) -> ArdDescriptor {
        let mut desc = ArdDescriptor::new();
        for &(field, field_value) in fields {
            set_explicit_field(&mut desc, 1, field, desc_value(field_value))
                .expect("accepted field");
        }
        set_explicit_field(&mut desc, 1, DescField::DataPtr, numeric_ptr(value))
            .expect("data pointer");
        desc
    }

    fn as_apd(explicit: &ArdDescriptor) -> ApdDescriptor {
        let mut apd = ApdDescriptor::new();
        explicit.clone_for_copy().apply_to_apd(&mut apd);
        apd
    }

    fn sent_values(apd: &ApdDescriptor) -> (String, String) {
        let mut ipd = IpdDescriptor::new();
        ipd.records.insert(
            1,
            IpdRecord {
                sql_data_type: sql::SqlDataType::NUMERIC,
                ..IpdRecord::default()
            },
        );
        let json = odbc_bindings_to_json(apd, &ipd, 1).expect("json bindings");
        let json: serde_json::Value = serde_json::from_str(&json).expect("valid json");
        let csv = odbc_bindings_to_csv(apd, &ipd, 1).expect("csv bindings");
        (
            json["1"]["value"]
                .as_str()
                .expect("string value")
                .to_string(),
            csv.trim_end().trim_matches('"').to_string(),
        )
    }

    fn read_apd_field(apd: &ApdDescriptor, field: DescField) -> i16 {
        let mut value = i16::MIN;
        get_apd_field(apd, 1, field, &mut value as *mut i16 as sql::Pointer).expect("readable");
        value
    }

    fn read_apd_rec(apd: &ApdDescriptor) -> (i16, sql::Len, i16, i16) {
        let (mut type_, mut length, mut precision, mut scale) = (0, 0, -1, -1);
        get_apd_rec::<Narrow>(
            apd,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut type_,
            std::ptr::null_mut(),
            &mut length,
            &mut precision,
            &mut scale,
            std::ptr::null_mut(),
            &mut Warnings::new(),
        )
        .expect("readable record");
        (type_, length, precision, scale)
    }

    /// Runs `test` with a statement, its implicit APD and an
    /// application-allocated descriptor.
    fn with_descriptors(test: impl FnOnce(sql::Handle, sql::Handle, sql::Handle)) {
        with_env(|_env, env_id| {
            let dbc = alloc_tracked_dbc(env_id);
            mark_dbc_connected(dbc);
            let stmt = alloc_statement(dbc).expect("statement");
            let explicit = alloc_descriptor(dbc).expect("descriptor");
            let guard = stmt_from_handle(stmt).expect("statement");
            let apd = guard.inner.lock().apd_handle.into();
            drop(guard);

            test(stmt, apd, explicit);

            free_descriptor(explicit).expect("free_descriptor");
            free_statement(stmt).expect("free_statement");
            mark_dbc_disconnected(dbc);
            free_connection(dbc).expect("free_connection");
        });
    }

    fn bind_numeric(stmt: sql::Handle, value: &sql::Numeric) {
        bind_parameter(
            stmt,
            1,
            sql::ParamType::Input as i16,
            CDataType::Numeric as i16,
            sql::SqlDataType::NUMERIC.0,
            18,
            4,
            numeric_ptr(value),
            0,
            std::ptr::null_mut(),
        )
        .expect("bound parameter");
    }

    fn set_field(desc: sql::Handle, field: DescField, value: sql::Pointer) {
        set_desc_field::<Narrow>(desc, 1, field as i16, value, 0).expect("accepted field");
    }

    fn set_numeric_scale_4(desc: sql::Handle, value: &sql::Numeric) {
        for (field, field_value) in NUMERIC_SCALE_4 {
            set_field(desc, field, desc_value(field_value));
        }
        set_field(desc, DescField::DataPtr, numeric_ptr(value));
    }

    fn precision_and_scale(desc: sql::Handle) -> (i16, i16) {
        let read = |field: DescField| {
            let mut value = i16::MIN;
            get_desc_field::<Narrow>(
                desc,
                1,
                field as i16,
                &mut value as *mut i16 as sql::Pointer,
                0,
                std::ptr::null_mut(),
                &mut Warnings::new(),
            )
            .expect("readable field");
            value
        };
        let fields = (read(DescField::Precision), read(DescField::Scale));

        let mut record = (i16::MIN, i16::MIN);
        get_desc_rec::<Narrow>(
            desc,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut record.0,
            &mut record.1,
            std::ptr::null_mut(),
            &mut Warnings::new(),
        )
        .expect("readable record");
        assert_eq!(record, fields);
        fields
    }

    fn sent_by(stmt: sql::Handle) -> String {
        let guard = stmt_from_handle(stmt).expect("statement");
        let inner = guard.inner.lock();
        inner.with_effective_apd(|apd| sent_values(apd).0)
    }

    #[test]
    fn implicit_apd_scale_applies_until_the_parameter_is_bound_again() {
        with_descriptors(|stmt, apd, _explicit| {
            let value = numeric_with_scale(0);
            bind_numeric(stmt, &value);
            set_numeric_scale_4(apd, &value);
            assert_eq!(sent_by(stmt), "0.1234");
            assert_eq!(precision_and_scale(apd), (8, 4));

            bind_numeric(stmt, &value);
            assert_eq!(sent_by(stmt), "1234");
            assert_eq!(precision_and_scale(apd), (38, 0));

            set_desc_rec(
                apd,
                1,
                CDataType::Numeric as i16,
                0,
                0,
                150,
                4,
                numeric_ptr(&value),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .expect("accepted record");
            assert_eq!(sent_by(stmt), "0.1234");
            assert_eq!(precision_and_scale(apd), (150, 4));

            set_field(apd, DescField::Precision, desc_value(151));
            assert_eq!(precision_and_scale(apd), (151, 4));
        });
    }

    #[test]
    fn application_descriptor_scale_applies_when_copied_or_active() {
        with_descriptors(|stmt, apd, explicit| {
            let value = numeric_with_scale(0);
            set_numeric_scale_4(explicit, &value);
            bind_numeric(stmt, &value);
            copy_desc(explicit, apd).expect("copied descriptor");
            assert_eq!(sent_by(stmt), "0.1234");
            assert_eq!(precision_and_scale(apd), (8, 4));

            bind_numeric(stmt, &value);
            set_stmt_attr(
                stmt,
                StmtAttr::AppParamDesc as i32,
                explicit.cast(),
                0,
                &mut Warnings::new(),
            )
            .expect("active descriptor");
            assert_eq!(sent_by(stmt), "0.1234");

            set_field(
                explicit,
                DescField::Type,
                desc_value(CDataType::Numeric as i16),
            );
            set_field(explicit, DescField::DataPtr, numeric_ptr(&value));
            assert_eq!(sent_by(stmt), "1234");
        });
    }

    #[test]
    fn apd_scale_applies_to_numeric_parameter_on_every_route() {
        let value = numeric_with_scale(0);
        let from_fields = apd_from_fields(&NUMERIC_SCALE_4, &value);

        let mut from_record = ApdDescriptor::new();
        set_apd_rec(
            &mut from_record,
            1,
            CDataType::Numeric as i16,
            0,
            8,
            4,
            numeric_ptr(&value),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .expect("record accepted");

        let from_explicit = as_apd(&explicit_from_fields(&NUMERIC_SCALE_4, &value));

        let mut copied = ArdDescriptor::new();
        from_fields.clone_for_copy().apply_to_ard(&mut copied);
        let from_copy = as_apd(&copied);

        for (route, apd) in [
            ("SQLSetDescField", &from_fields),
            ("SQLSetDescRec", &from_record),
            ("explicit descriptor", &from_explicit),
            ("SQLCopyDesc", &from_copy),
        ] {
            let expected = ("0.1234".to_string(), "0.1234".to_string());
            assert_eq!(sent_values(apd), expected, "{route}");
            assert_eq!(read_apd_field(apd, DescField::Precision), 8, "{route}");
            assert_eq!(read_apd_field(apd, DescField::Scale), 4, "{route}");
        }
    }

    #[test]
    fn numeric_parameter_uses_struct_scale_until_apd_scale_is_set() {
        let value = numeric_with_scale(2);
        let apd = apd_from_fields(&NUMERIC_SCALE_4[..2], &value);

        assert_eq!(sent_values(&apd).0, "12.34");
        assert_eq!(read_apd_field(&apd, DescField::Scale), 0);
    }

    #[test]
    fn writing_back_a_read_record_keeps_precision_and_scale() {
        let value = numeric_with_scale(0);
        let mut apd = apd_from_fields(&NUMERIC_SCALE_4, &value);
        let mut explicit = explicit_from_fields(&NUMERIC_SCALE_4, &value);
        let (mut type_, mut length, mut precision, mut scale) = read_apd_rec(&apd);
        assert_eq!((precision, scale), (8, 4));
        set_apd_rec(
            &mut apd,
            1,
            type_,
            length,
            precision,
            scale,
            numeric_ptr(&value),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .expect("writable record");
        assert_eq!(sent_values(&apd).0, "0.1234");

        (precision, scale) = (-1, -1);
        get_ard_rec::<Narrow>(
            &explicit,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut type_,
            std::ptr::null_mut(),
            &mut length,
            &mut precision,
            &mut scale,
            std::ptr::null_mut(),
            &mut Warnings::new(),
        )
        .expect("readable record");
        assert_eq!((precision, scale), (8, 4));
        set_ard_rec(
            &mut explicit,
            1,
            type_,
            length,
            precision,
            scale,
            numeric_ptr(&value),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
        .expect("writable record");
        assert_eq!(sent_values(&as_apd(&explicit)).0, "0.1234");
    }

    #[test]
    fn setting_type_resets_precision_and_scale_of_parameter_records() {
        let value = numeric_with_scale(2);
        for type_field in [DescField::Type, DescField::ConciseType] {
            let mut fields = NUMERIC_SCALE_4.to_vec();
            fields.push((type_field, CDataType::Numeric as i16));

            for apd in [
                apd_from_fields(&fields, &value),
                as_apd(&explicit_from_fields(&fields, &value)),
            ] {
                assert_eq!(sent_values(&apd).0, "12.34", "{type_field:?}");
                assert_eq!(read_apd_field(&apd, DescField::Precision), 38);
                assert_eq!(read_apd_field(&apd, DescField::Scale), 0);
            }
        }
    }

    #[test]
    fn active_application_descriptor_follows_records_rebinding_and_copies() {
        with_descriptors(|stmt, apd, explicit| {
            let value = numeric_with_scale(0);
            bind_numeric(stmt, &value);
            set_numeric_scale_4(apd, &value);
            set_stmt_attr(
                stmt,
                StmtAttr::AppParamDesc as i32,
                explicit.cast(),
                0,
                &mut Warnings::new(),
            )
            .expect("active application descriptor");
            set_desc_rec(
                explicit,
                1,
                CDataType::Numeric as i16,
                0,
                0,
                8,
                2,
                numeric_ptr(&value),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
            .expect("accepted record");
            assert_eq!(sent_by(stmt), "12.34");
            assert_eq!(precision_and_scale(explicit), (8, 2));

            bind_numeric(stmt, &value);
            assert_eq!(sent_by(stmt), "1234");

            copy_desc(apd, explicit).expect("copied descriptor");
            assert_eq!(sent_by(stmt), "0.1234");
            assert_eq!(precision_and_scale(explicit), (8, 4));
        });
    }

    #[test]
    fn unset_precision_reads_as_38_for_numeric_records_only() {
        with_descriptors(|stmt, apd, explicit| {
            let guard = stmt_from_handle(stmt).expect("statement");
            let ard = guard.inner.lock().ard_handle.into();
            drop(guard);

            for (name, desc) in [("APD", apd), ("ARD", ard), ("explicit", explicit)] {
                for (c_type, precision) in [(CDataType::Numeric, 38), (CDataType::Char, 0)] {
                    set_field(desc, DescField::Type, desc_value(c_type as i16));
                    assert_eq!(
                        precision_and_scale(desc),
                        (precision, 0),
                        "{name} {c_type:?}"
                    );
                }

                set_desc_rec(
                    desc,
                    1,
                    CDataType::Numeric as i16,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
                .expect("accepted record");
                assert_eq!(precision_and_scale(desc), (0, 0), "{name}");
            }
        });
    }

    #[test]
    fn rejected_apd_field_does_not_create_a_record() {
        let mut apd = ApdDescriptor::new();
        for (field, value) in [
            (DescField::Type, i16::MAX),
            (DescField::ConciseType, i16::MAX),
            (DescField::ParameterType, sql::ParamType::Input as i16),
        ] {
            set_apd_field(&mut apd, 1, field, desc_value(value)).expect_err("rejected field");
            assert!(apd.records.is_empty(), "{field:?}");
        }
    }

    #[test]
    fn setting_type_keeps_precision_and_scale_of_implicit_ard() {
        let mut ard = ArdDescriptor::new();
        for (field, value) in [
            (DescField::Precision, 8),
            (DescField::Scale, 4),
            (DescField::Type, CDataType::Numeric as i16),
        ] {
            set_ard_field(&mut ard, 1, field, desc_value(value)).expect("accepted field");
        }

        assert_eq!(ard.bindings[&1].precision, Some(8));
        assert_eq!(ard.bindings[&1].scale, Some(4));
    }

    #[test]
    fn apd_rejects_precision_of_interval_types_instead_of_ignoring_it() {
        for type_ in [CDataType::IntervalSecond, CDataType::IntervalDayToSecond] {
            let mut apd = ApdDescriptor::new();
            set_apd_field(&mut apd, 1, DescField::Type, desc_value(type_ as i16))
                .expect("accepted type");
            let error = set_apd_field(&mut apd, 1, DescField::Precision, desc_value(3))
                .expect_err("precision has no effect");
            assert_eq!(
                error.to_sql_state(),
                SqlState::InvalidDescriptorFieldIdentifier
            );
            assert_eq!(read_apd_field(&apd, DescField::Precision), 0);
        }
    }

    #[test]
    fn apd_accepts_any_precision_and_scale_on_non_numeric_record() {
        let mut apd = ApdDescriptor::new();
        for value in [i16::MIN, -1, 0, 53, 150, i16::MAX] {
            for field in [DescField::Precision, DescField::Scale] {
                set_apd_field(&mut apd, 1, field, desc_value(value)).expect("accepted field");
                assert_eq!(read_apd_field(&apd, field), value);
            }
        }
        assert_eq!(apd.records.len(), 1);
        assert_eq!(apd.records[&1].value_type, ApdRecord::default().value_type);
    }

    #[test]
    fn ipd_set_desc_rec_returns_hyc00_for_published_unbindable_types() {
        for type_ in [2003_i16, 2004, 2005, 2006] {
            let mut ipd = IpdDescriptor::new();
            let error = set_ipd_rec(&mut ipd, 1, type_, 0, 0).expect_err("must not set");
            assert!(
                matches!(error, OdbcError::UnsupportedSqlDataType { value, .. } if value == type_),
                "type = {type_}, error = {error:?}"
            );
            assert_eq!(
                error.to_sql_state(),
                SqlState::OptionalFeatureNotImplemented
            );
            assert!(ipd.records.is_empty());
        }
    }

    #[test]
    fn ipd_set_desc_rec_keeps_hy021_for_unrecognised_type() {
        let mut ipd = IpdDescriptor::new();
        let error = set_ipd_rec(&mut ipd, 1, 2007, 0, 0).expect_err("must not set");
        assert!(matches!(
            error,
            OdbcError::InconsistentDescriptorInfo { .. }
        ));
        assert_eq!(
            error.to_sql_state(),
            SqlState::InconsistentDescriptorInformation
        );
        assert!(ipd.records.is_empty());
    }
}
