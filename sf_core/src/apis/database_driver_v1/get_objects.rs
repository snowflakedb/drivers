//! GetObjects engine — implements the ADBC-shaped `ConnectionGetObjects` RPC.
//!
//! This metadata engine is exposed through the core RPC; in-repo wrappers do not call it.
//! It executes `SHOW` commands against Snowflake and returns a nested Arrow result set.
//!
//! ## Depth constants
//! - `DEPTH_CATALOGS`   (1): list databases
//! - `DEPTH_DB_SCHEMAS` (2): list schemas
//! - `DEPTH_TABLES`     (3): list tables/views
//! - `DEPTH_COLUMNS`    (4): list columns
//!
//! ## Result schema (nested ADBC format)
//! `catalog_name: utf8`
//! `catalog_db_schemas: list<struct<db_schema_name, db_schema_tables: list<struct<...>>>>`
//!
//! See `nested_get_objects_schema()` and the `FIELD_*` constants for the exact schema.

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use arrow::array::{
    Array, ArrayRef, BooleanArray, Int32Array, Int64Array, LargeListArray, LargeStringArray,
    RecordBatch, RecordBatchReader, StringArray, StructArray, TimestampMicrosecondArray,
    TimestampNanosecondArray, new_empty_array,
};
use arrow::buffer::{NullBuffer, OffsetBuffer, ScalarBuffer};
use arrow::datatypes::{DataType, Field, Fields, Schema, SchemaRef};
use futures::{StreamExt, TryStreamExt};
use snafu::{OptionExt, ResultExt};
use tokio::sync::Mutex;

use super::connection::{Connection, with_valid_session};
use super::error::*;
use super::global_state::DatabaseDriverV1;
use super::like_pattern;
use super::query_submit::{
    AbortReport, PollRefresh, RequestAbort, TimedOut, abort_after_timeout, poll_until_complete,
    run_reporting_abort, wait_until,
};
use crate::apis::operation_ctx::{CleanupScope, CleanupWait, OperationCtx};
use crate::chunks::PrefetchConfig;
use crate::config::retry::RetryPolicy;
use crate::config::settings::Settings;
use crate::handle_manager::Handle;
use crate::rest::snowflake::{
    DetachableQueryOutcome, OBJECT_NOT_FOUND, QueryInput, QueryOptions,
    SHARED_DATABASE_UNAVAILABLE, SHOW_NO_MATCH, snowflake_query_with_client_detachable,
};
// ---------------------------------------------------------------------------
// Depth constants (public — used by wrapper to map SQLTables special cases)
// ---------------------------------------------------------------------------

pub const DEPTH_CATALOGS: i32 = 1;
pub const DEPTH_DB_SCHEMAS: i32 = 2;
pub const DEPTH_TABLES: i32 = 3;
pub const DEPTH_COLUMNS: i32 = 4; // deferred
/// Live GetObjects(columns), before exact-table pushdown (2026-10-28):
/// at 16 matching schemas, four in-flight SHOWs had a 13.88s median vs
/// 18.84s sequential, 15.00s unbounded, and 35.50s for IN DATABASE.
/// Bound requests, not the number of matched scopes.
const MAX_CONCURRENT_METADATA_SHOWS: usize = 4;

// ---------------------------------------------------------------------------
// Arrow field-name constants (public — wrapper flatten uses them to avoid drift)
// ---------------------------------------------------------------------------

pub const FIELD_CATALOG_NAME: &str = "catalog_name";
pub const FIELD_CATALOG_DB_SCHEMAS: &str = "catalog_db_schemas";
pub const FIELD_DB_SCHEMA_NAME: &str = "db_schema_name";
pub const FIELD_DB_SCHEMA_TABLES: &str = "db_schema_tables";
pub const FIELD_TABLE_NAME: &str = "table_name";
pub const FIELD_TABLE_TYPE: &str = "table_type";
pub const FIELD_TABLE_COLUMNS: &str = "table_columns";
pub const FIELD_TABLE_CONSTRAINTS: &str = "table_constraints";

// Column struct sub-fields (within table_columns list items)
pub const FIELD_COLUMN_NAME: &str = "column_name";
pub const FIELD_COLUMN_ORDINAL_POSITION: &str = "ordinal_position";
pub const FIELD_COLUMN_LOGICAL_TYPE: &str = "logical_type";
pub const FIELD_COLUMN_PRECISION: &str = "precision";
pub const FIELD_COLUMN_SCALE: &str = "scale";
pub const FIELD_COLUMN_CHAR_LENGTH: &str = "char_length";
pub const FIELD_COLUMN_BYTE_LENGTH: &str = "byte_length";
pub const FIELD_COLUMN_NULLABLE: &str = "nullable";
pub const FIELD_COLUMN_DEF: &str = "column_def";
pub const FIELD_COLUMN_REMARKS: &str = "remarks";

// ---------------------------------------------------------------------------
// Nested ADBC Arrow schema (single source of truth, cached)
// ---------------------------------------------------------------------------

fn column_fields() -> Fields {
    Fields::from(vec![
        Field::new(FIELD_COLUMN_NAME, DataType::Utf8, true),
        Field::new(FIELD_COLUMN_ORDINAL_POSITION, DataType::Int32, false),
        Field::new(FIELD_COLUMN_LOGICAL_TYPE, DataType::Utf8, true),
        Field::new(FIELD_COLUMN_PRECISION, DataType::Int32, true),
        Field::new(FIELD_COLUMN_SCALE, DataType::Int32, true),
        Field::new(FIELD_COLUMN_CHAR_LENGTH, DataType::Int64, true),
        Field::new(FIELD_COLUMN_BYTE_LENGTH, DataType::Int64, true),
        Field::new(FIELD_COLUMN_NULLABLE, DataType::Boolean, false),
        Field::new(FIELD_COLUMN_DEF, DataType::Utf8, true),
        Field::new(FIELD_COLUMN_REMARKS, DataType::Utf8, true),
    ])
}

fn table_fields() -> Fields {
    Fields::from(vec![
        Field::new(FIELD_TABLE_NAME, DataType::Utf8, true),
        Field::new(FIELD_TABLE_TYPE, DataType::Utf8, true),
        Field::new(
            FIELD_TABLE_COLUMNS,
            DataType::LargeList(Arc::new(Field::new(
                "item",
                DataType::Struct(column_fields()),
                true,
            ))),
            true,
        ),
        Field::new(
            FIELD_TABLE_CONSTRAINTS,
            DataType::LargeList(Arc::new(Field::new("item", DataType::Utf8, true))),
            true,
        ),
    ])
}

fn schema_fields() -> Fields {
    Fields::from(vec![
        Field::new(FIELD_DB_SCHEMA_NAME, DataType::Utf8, true),
        Field::new(
            FIELD_DB_SCHEMA_TABLES,
            DataType::LargeList(Arc::new(Field::new(
                "item",
                DataType::Struct(table_fields()),
                true,
            ))),
            true,
        ),
    ])
}

/// The nested Arrow schema returned by `connection_get_objects`.
/// The wrapper flatten reads field names from the `FIELD_*` constants above,
/// never from hard-coded strings, to ensure producer/consumer stay in sync.
pub fn nested_get_objects_schema() -> SchemaRef {
    static SCHEMA: LazyLock<SchemaRef> = LazyLock::new(|| {
        Arc::new(Schema::new(vec![
            Field::new(FIELD_CATALOG_NAME, DataType::Utf8, true),
            Field::new(
                FIELD_CATALOG_DB_SCHEMAS,
                DataType::LargeList(Arc::new(Field::new(
                    "item",
                    DataType::Struct(schema_fields()),
                    true,
                ))),
                true,
            ),
        ]))
    });
    SCHEMA.clone()
}

// ---------------------------------------------------------------------------
// Public request type
// ---------------------------------------------------------------------------

/// Request parameters shared by the Arrow and typed GetObjects APIs.
#[derive(Debug, Clone)]
pub struct GetObjectsRequest {
    pub conn_handle: Handle,
    pub depth: i32,
    pub catalog: Option<String>,
    pub db_schema: Option<String>,
    pub table_name: Option<String>,
    pub table_type: Vec<String>,
    pub column_name: Option<String>,
}

/// An owned catalog node in the typed GetObjects metadata tree.
///
/// `db_schemas` is empty at catalog depth. At deeper depths, the fetcher
/// returns only catalogs with matching schemas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogMetadata {
    pub catalog_name: String,
    pub db_schemas: Vec<DbSchemaMetadata>,
}

/// An owned schema node in the typed GetObjects metadata tree.
///
/// `tables` is empty at schema depth. At deeper depths, the fetcher returns
/// only schemas with matching tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbSchemaMetadata {
    pub db_schema_name: String,
    pub tables: Vec<TableMetadata>,
}

/// A normalized table or view kind returned by `SHOW OBJECTS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableType {
    Table,
    View,
}

impl TableType {
    /// The ADBC table-type value used in the nested Arrow result.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Table => "TABLE",
            Self::View => "VIEW",
        }
    }
}

/// An owned table node in the typed GetObjects metadata tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableMetadata {
    pub table_name: String,
    /// `None` at column depth: `SHOW COLUMNS` does not report table kind.
    pub table_type: Option<TableType>,
    /// Columns are empty when the requested depth stops at tables.
    pub columns: Vec<ColumnDescriptor>,
}

// ---------------------------------------------------------------------------
// kind → TABLE_TYPE normalization
// ---------------------------------------------------------------------------

fn normalize_kind(kind: &str) -> TableType {
    match kind.to_uppercase().as_str() {
        "TABLE" | "TRANSIENT TABLE" | "TEMPORARY TABLE" | "EXTERNAL TABLE" | "ICEBERG TABLE"
        | "EVENT TABLE" | "HYBRID TABLE" | "MATERIALIZED TABLE" => TableType::Table,
        "VIEW" | "MATERIALIZED VIEW" | "SECURE VIEW" => TableType::View,
        _ => TableType::Table,
    }
}

// ---------------------------------------------------------------------------
// SQL building helpers
// ---------------------------------------------------------------------------

/// Escape a Snowflake double-quoted identifier segment (`"` → `""`).
fn escape_dq(s: &str) -> String {
    s.replace('"', "\"\"")
}

/// Escape a SHOW LIKE pattern value for single-quoted Snowflake patterns.
///
/// Snowflake string literals treat `\` as an escape character by default, so a
/// literal backslash must be doubled before the value is wrapped in single
/// quotes. Order matters: escape `\` first, then `'`. Otherwise a trailing
/// backslash (e.g. `AB\`) would escape the closing quote and produce an
/// unterminated literal — which fails GetObjects with a SQLSTATE 42000 syntax
/// error.
fn escape_show_like(pattern: &str) -> String {
    pattern.replace('\\', "\\\\").replace('\'', "\\'")
}

// ---------------------------------------------------------------------------
// Main entry point
// ---------------------------------------------------------------------------

/// A cancellable `SHOW`: the scope the abort cleanup registers on, and the
/// report that cleanup writes. `None` when this call cannot be cancelled.
type ShowCancel = Option<(CleanupScope, AbortReport)>;

impl DatabaseDriverV1 {
    /// Returns GetObjects metadata as an owned tree.
    ///
    /// Unlike [`Self::connection_get_objects`], this API does not encode the
    /// metadata into an Arrow result-set handle. Child vectors are empty at
    /// depths that stop before them; at deeper depths, only parents with
    /// matching children are returned. Arrow nullability comes from the request depth.
    /// Like the Arrow API, this skips missing, unauthorized, or unshared scopes
    /// and propagates other `SHOW` errors. Cancelling aborts each in-flight `SHOW`
    /// and stops any result chunk drain.
    pub async fn connection_get_objects_typed(
        &self,
        operation_ctx: Option<&OperationCtx>,
        req: GetObjectsRequest,
    ) -> Result<Vec<CatalogMetadata>, ApiError> {
        let report = AbortReport::default();
        let fetch = async {
            let (_, metadata) = self
                .fetch_get_objects_metadata(req, operation_ctx, &report)
                .await?;
            Ok(metadata)
        };
        run_reporting_abort(
            operation_ctx,
            "connection_get_objects_typed",
            &report,
            Box::pin(fetch),
        )
        .await
    }

    /// Cancelling aborts each in-flight `SHOW` by the request id it was submitted
    /// with, and stops a chunk drain that is still reading a result.
    /// A missing, unauthorized, or unshared scope yields no rows; other SHOW errors fail the call.
    pub async fn connection_get_objects(
        &self,
        operation_ctx: Option<&OperationCtx>,
        req: GetObjectsRequest,
    ) -> Result<super::result_set::ResultSetInfo, ApiError> {
        let report = AbortReport::default();
        let fetch = async {
            let depth = req.depth;
            let (conn_ptr, metadata) = self
                .fetch_get_objects_metadata(req, operation_ctx, &report)
                .await?;
            let batch = build_metadata_batch(&metadata, depth)?;
            let http_client = {
                let conn = conn_ptr.lock().await;
                conn.http_client
                    .clone()
                    .context(ConnectionNotInitializedSnafu)?
            };

            self.register_arrow_batch_as_result_set(&batch, http_client)
        };
        run_reporting_abort(
            operation_ctx,
            "connection_get_objects",
            &report,
            Box::pin(fetch),
        )
        .await
    }

    async fn fetch_get_objects_metadata(
        &self,
        req: GetObjectsRequest,
        operation_ctx: Option<&OperationCtx>,
        report: &AbortReport,
    ) -> Result<(Arc<Mutex<Connection>>, Vec<CatalogMetadata>), ApiError> {
        let conn_ptr = self
            .connections
            .get_obj(req.conn_handle)
            .context(InvalidArgumentSnafu {
                argument: "Connection handle not found".to_string(),
            })?;
        let _session_guard = self.lock_session_if_needed(&conn_ptr).await;

        let (catalog_filter, schema_filter, cleanup_wait) = {
            let conn = conn_ptr.lock().await;
            apply_connection_context(&conn, req.catalog, req.db_schema).await
        };
        let show_cancel = operation_ctx.map(|operation| {
            (
                operation.bind_cleanup_scope(cleanup_wait).clone(),
                report.clone(),
            )
        });

        let metadata = match req.depth {
            DEPTH_CATALOGS => {
                fetch_catalogs(&conn_ptr, catalog_filter.as_deref(), show_cancel).await?
            }
            DEPTH_DB_SCHEMAS => {
                fetch_schemas(
                    &conn_ptr,
                    catalog_filter.as_deref(),
                    schema_filter.as_deref(),
                    show_cancel,
                )
                .await?
            }
            DEPTH_TABLES => {
                let table_types = normalize_table_types(&req.table_type);
                fetch_tables(
                    &conn_ptr,
                    catalog_filter.as_deref(),
                    schema_filter.as_deref(),
                    req.table_name.as_deref(),
                    &table_types,
                    show_cancel,
                )
                .await?
            }
            DEPTH_COLUMNS => {
                fetch_columns(
                    &conn_ptr,
                    catalog_filter.as_deref(),
                    schema_filter.as_deref(),
                    req.table_name.as_deref(),
                    req.column_name.as_deref(),
                    show_cancel,
                )
                .await?
            }
            other => {
                return InvalidArgumentSnafu {
                    argument: format!("GetObjects depth {other} is invalid (expected 1..=4)"),
                }
                .fail();
            }
        };

        Ok((conn_ptr, metadata))
    }
}

// ---------------------------------------------------------------------------
// Connection-context substitution
// ---------------------------------------------------------------------------

async fn apply_connection_context(
    conn: &Connection,
    catalog: Option<String>,
    schema: Option<String>,
) -> (Option<String>, Option<String>, CleanupWait) {
    let use_ctx = {
        let cache = conn.session_parameters.read().await;
        cache.get_bool_or("CLIENT_METADATA_REQUEST_USE_CONNECTION_CTX", false)
    };

    let cleanup_wait = conn.timeout_config.cleanup_wait;

    if !use_ctx {
        return (catalog, schema, cleanup_wait);
    }

    let final_names = conn.final_session_names.read().ok();

    let resolved_catalog =
        catalog.or_else(|| final_names.as_ref().and_then(|n| n.database.clone()));
    let resolved_schema = schema.or_else(|| final_names.as_ref().and_then(|n| n.schema.clone()));

    (resolved_catalog, resolved_schema, cleanup_wait)
}

// ---------------------------------------------------------------------------
// CATALOGS depth
// ---------------------------------------------------------------------------

async fn fetch_catalogs(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Vec<CatalogMetadata>, ApiError> {
    let names = fetch_catalog_names(conn_ptr, catalog_filter, show_cancel).await?;
    Ok(names
        .into_iter()
        .map(|catalog_name| CatalogMetadata {
            catalog_name,
            db_schemas: Vec::new(),
        })
        .collect())
}

async fn fetch_catalog_names(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Vec<String>, ApiError> {
    let rows = execute_show(conn_ptr, "SHOW DATABASES IN ACCOUNT", show_cancel).await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let name = get_column(row, "name")?;
            if catalog_filter.is_some_and(|pattern| !like_pattern::matches(pattern, name)) {
                return None;
            }
            Some(name.to_string())
        })
        .collect())
}

// An exact catalog already has a useful SHOW scope; only a LIKE pattern
// requires discovery of its concrete database names.
async fn resolve_catalog_pattern(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Option<Vec<String>>, ApiError> {
    match catalog_filter {
        Some(pattern) if like_pattern::is_exact(pattern).is_none() => {
            fetch_catalog_names(conn_ptr, Some(pattern), show_cancel)
                .await
                .map(Some)
        }
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// DB_SCHEMAS depth
// ---------------------------------------------------------------------------

async fn fetch_schemas(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Vec<CatalogMetadata>, ApiError> {
    let catalogs = resolve_catalog_pattern(conn_ptr, catalog_filter, show_cancel.clone()).await?;
    let schemas = fetch_schema_names(
        conn_ptr,
        catalog_filter,
        schema_filter,
        catalogs.as_deref(),
        show_cancel,
    )
    .await?;
    Ok(schemas
        .into_iter()
        .map(|(catalog_name, schemas)| CatalogMetadata {
            catalog_name,
            db_schemas: schemas
                .into_iter()
                .map(|db_schema_name| DbSchemaMetadata {
                    db_schema_name,
                    tables: Vec::new(),
                })
                .collect(),
        })
        .collect())
}

/// Scope schema discovery to every resolved database, not unrelated databases.
fn schema_lookup_scopes(
    catalog_filter: Option<&str>,
    resolved_catalogs: Option<&[String]>,
) -> Vec<String> {
    if let Some(catalogs) = resolved_catalogs {
        return catalogs.iter().map(|cat| database_scope(cat)).collect();
    }
    match catalog_filter
        .and_then(like_pattern::is_exact)
        .filter(|literal| !literal.is_empty())
    {
        Some(cat) => vec![database_scope(&cat)],
        None => vec!["IN ACCOUNT".to_string()],
    }
}

async fn fetch_schema_names(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
    resolved_catalogs: Option<&[String]>,
    show_cancel: ShowCancel,
) -> Result<BTreeMap<String, Vec<String>>, ApiError> {
    let scopes = schema_lookup_scopes(catalog_filter, resolved_catalogs);
    let rows = execute_scoped_show(conn_ptr, "SHOW SCHEMAS", "", &scopes, show_cancel).await?;
    Ok(schema_names_from_rows(&rows, catalog_filter, schema_filter))
}

fn schema_names_from_rows(
    rows: &[Vec<(String, String)>],
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
) -> BTreeMap<String, Vec<String>> {
    let mut by_catalog: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for row in rows {
        let db_name = match get_column(row, "database_name") {
            Some(n) => n,
            None => continue,
        };
        let schema_name = match get_column(row, "name") {
            Some(n) => n,
            None => continue,
        };

        if catalog_filter.is_some_and(|pattern| !like_pattern::matches(pattern, db_name))
            || schema_filter.is_some_and(|pattern| !like_pattern::matches(pattern, schema_name))
        {
            continue;
        }
        by_catalog
            .entry(db_name.to_string())
            .or_default()
            .push(schema_name.to_string());
    }
    by_catalog
}

fn database_scope(cat: &str) -> String {
    format!("IN DATABASE \"{}\"", escape_dq(cat))
}

fn schema_scope(cat: &str, sch: &str) -> String {
    format!("IN SCHEMA \"{}\".\"{}\"", escape_dq(cat), escape_dq(sch))
}

fn table_scope(cat: &str, sch: &str, tbl: &str) -> String {
    format!(
        "IN TABLE \"{}\".\"{}\".\"{}\"",
        escape_dq(cat),
        escape_dq(sch),
        escape_dq(tbl)
    )
}

/// Select the narrowest SHOW scope when catalog and schema names are exact.
fn scope_for_exact_names(
    catalog: Option<&str>,
    schema: Option<&str>,
    table: Option<&str>,
) -> String {
    match (
        catalog.filter(|name| !name.is_empty()),
        schema.filter(|name| !name.is_empty()),
        table,
    ) {
        (Some(cat), Some(sch), Some(tbl)) => table_scope(cat, sch, tbl),
        (Some(cat), Some(sch), _) => schema_scope(cat, sch),
        (Some(cat), _, _) => database_scope(cat),
        _ => "IN ACCOUNT".to_string(),
    }
}

/// Query only matching schemas; a database-wide SHOW would scan schemas the
/// pattern excluded. An exact table can narrow each resolved SHOW COLUMNS.
/// No matching schemas means no deeper SHOW.
fn scopes_for_schemas(
    schemas: &BTreeMap<String, Vec<String>>,
    exact_table: Option<&str>,
) -> Vec<String> {
    schemas
        .iter()
        .flat_map(|(cat, names)| {
            names.iter().map(move |sch| match exact_table {
                Some(tbl) => table_scope(cat, sch, tbl),
                None => schema_scope(cat, sch),
            })
        })
        .collect()
}

async fn object_show_scopes(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
    exact_table: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Vec<String>, ApiError> {
    let exact_catalog = catalog_filter.and_then(like_pattern::is_exact);
    let exact_schema = schema_filter.and_then(like_pattern::is_exact);
    if (catalog_filter.is_some() && exact_catalog.is_none())
        || (schema_filter.is_some() && exact_schema.is_none())
    {
        let catalogs =
            resolve_catalog_pattern(conn_ptr, catalog_filter, show_cancel.clone()).await?;
        let schemas = fetch_schema_names(
            conn_ptr,
            catalog_filter,
            schema_filter,
            catalogs.as_deref(),
            show_cancel,
        )
        .await?;
        return Ok(scopes_for_schemas(&schemas, exact_table));
    }
    Ok(vec![scope_for_exact_names(
        exact_catalog.as_deref(),
        exact_schema.as_deref(),
        exact_table,
    )])
}

// ---------------------------------------------------------------------------
// TABLES depth
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum TableTypeFilter {
    All,
    Explicit(Vec<TableType>),
    /// Caller supplied table-type keywords, but none were TABLE or VIEW (e.g. "SYNONYM").
    /// Legacy returns an empty result set rather than falling back to All.
    Unsupported,
}

fn normalize_table_types(types: &[String]) -> TableTypeFilter {
    if types.is_empty() {
        return TableTypeFilter::All;
    }
    if types.len() == 1 && types[0].trim() == "%" {
        return TableTypeFilter::All;
    }
    let normalized: Vec<TableType> = types
        .iter()
        .filter_map(|t| {
            let kind = t.trim();
            if kind.eq_ignore_ascii_case("TABLE") {
                Some(TableType::Table)
            } else if kind.eq_ignore_ascii_case("VIEW") {
                Some(TableType::View)
            } else {
                None
            }
        })
        .collect();

    if normalized.is_empty() {
        TableTypeFilter::Unsupported
    } else {
        TableTypeFilter::Explicit(normalized)
    }
}

async fn fetch_tables(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
    table_name_filter: Option<&str>,
    table_types: &TableTypeFilter,
    show_cancel: ShowCancel,
) -> Result<Vec<CatalogMetadata>, ApiError> {
    if matches!(table_types, TableTypeFilter::Unsupported) {
        return Ok(Vec::new());
    }
    // Empty string means "match nothing"; skip the server query (like_pattern::matches("", _) is false).
    if matches!(table_name_filter, Some("")) {
        return Ok(Vec::new());
    }

    let scopes = object_show_scopes(
        conn_ptr,
        catalog_filter,
        schema_filter,
        None,
        show_cancel.clone(),
    )
    .await?;
    // Always issue `SHOW OBJECTS`: it lists both tables and views with a
    // reliable `kind` column. `SHOW VIEWS` omits `kind` on some Snowflake
    // versions, so switching commands per requested type leaves the row
    // loop unable to tell tables and views apart. The TABLE/VIEW distinction
    // is applied client-side via the `kind`-derived `normalized_type` below.
    let like_clause = build_like_clause(table_name_filter);
    let rows =
        execute_scoped_show(conn_ptr, "SHOW OBJECTS", &like_clause, &scopes, show_cancel).await?;

    let mut by_cat_sch: BTreeMap<String, BTreeMap<String, Vec<TableMetadata>>> = BTreeMap::new();

    for row in &rows {
        let db_name = match get_column(row, "database_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let sch_name = match get_column(row, "schema_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let tbl_name = match get_column(row, "name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let kind = get_column(row, "kind").unwrap_or("TABLE");
        let normalized_type = normalize_kind(kind);

        if let Some(pattern) = catalog_filter
            && !like_pattern::matches(pattern, &db_name)
        {
            continue;
        }
        if let Some(pattern) = schema_filter
            && !like_pattern::matches(pattern, &sch_name)
        {
            continue;
        }
        if let Some(pattern) = table_name_filter
            && !like_pattern::matches(pattern, &tbl_name)
        {
            continue;
        }
        if let TableTypeFilter::Explicit(allowed) = table_types
            && !allowed.contains(&normalized_type)
        {
            continue;
        }

        by_cat_sch
            .entry(db_name)
            .or_default()
            .entry(sch_name)
            .or_default()
            .push(TableMetadata {
                table_name: tbl_name,
                table_type: Some(normalized_type),
                columns: Vec::new(),
            });
    }

    Ok(by_cat_sch
        .into_iter()
        .map(|(catalog_name, schemas)| CatalogMetadata {
            catalog_name,
            db_schemas: schemas
                .into_iter()
                .map(|(db_schema_name, tables)| DbSchemaMetadata {
                    db_schema_name,
                    tables,
                })
                .collect(),
        })
        .collect())
}

/// Build a `LIKE '…'` clause for `SHOW` commands.
///
/// Returns an empty string for `None` or `Some("")` so callers can pass the
/// pattern directly without pre-filtering. Snowflake SHOW LIKE does not honour
/// `\` escapes, so they are stripped for coarse server-side narrowing;
/// client-side `like_pattern::matches` re-applies the original pattern.
fn build_like_clause(pattern: Option<&str>) -> String {
    match pattern {
        None | Some("") => String::new(),
        Some(p) => {
            let coarse = like_pattern::strip_escapes_for_show_like(p);
            format!("LIKE '{}'", escape_show_like(&coarse))
        }
    }
}

/// Snowflake requires `LIKE` before `IN …` (e.g. `SHOW OBJECTS LIKE 'x' IN SCHEMA db.sch`).
fn format_show_sql(show_cmd: &str, like_clause: &str, scope: &str) -> String {
    if like_clause.is_empty() {
        format!("{show_cmd} {scope}")
    } else {
        format!("{show_cmd} {like_clause} {scope}")
    }
}
/// `buffered` limits in-flight requests while preserving scope order (including
/// each table's column ordinals). `execute_show` skips not-found scopes; other
/// errors still fail the whole GetObjects call.
async fn execute_scoped_show(
    conn_ptr: &Arc<Mutex<Connection>>,
    show_cmd: &str,
    like_clause: &str,
    scopes: &[String],
    show_cancel: ShowCancel,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    let conn_ptr = Arc::clone(conn_ptr);
    let results: Vec<_> = futures::stream::iter(scopes.iter().cloned())
        .map(|scope| {
            let sql = format_show_sql(show_cmd, like_clause, &scope);
            let conn_ptr = Arc::clone(&conn_ptr);
            let show_cancel = show_cancel.clone();
            async move { execute_show(&conn_ptr, &sql, show_cancel).await }
        })
        .buffered(MAX_CONCURRENT_METADATA_SHOWS)
        .try_collect()
        .await?;
    Ok(results.into_iter().flatten().collect())
}

// ---------------------------------------------------------------------------
// SHOW query execution
// ---------------------------------------------------------------------------

/// Snowflake codes for a missing or unauthorized object (2003), a SHOW with no
/// match (2043), or a shared database that is no longer available (3030).
/// SQLSTATE alone is insufficient: 42000 also covers syntax and access errors.
fn is_show_not_found(err: &ApiError) -> bool {
    matches!(err, ApiError::Query { .. })
        && matches!(
            err.vendor_code(),
            Some(OBJECT_NOT_FOUND | SHOW_NO_MATCH | SHARED_DATABASE_UNAVAILABLE)
        )
}

fn map_execute_show_error(
    err: ApiError,
    sql: &str,
    log_query_text: bool,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    if is_show_not_found(&err) {
        if log_query_text {
            tracing::info!("SHOW query not found (returning empty): {sql}: {err}");
        } else {
            tracing::debug!("SHOW query not found (returning empty): {err}");
        }
        Ok(Vec::new())
    } else {
        Err(err)
    }
}

/// Executes a SHOW query and returns rows as `Vec<Vec<(column_name, value)>>`.
/// Only maps Snowflake's missing-object / no-match / unshared codes to an empty result;
/// all other failures propagate as [`ApiError`].
async fn execute_show(
    conn_ptr: &Arc<Mutex<Connection>>,
    sql: &str,
    show_cancel: ShowCancel,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    match execute_rows(conn_ptr, sql, show_cancel).await {
        Err(err) => {
            let log_query_text = conn_ptr
                .lock()
                .await
                .query_transport_parameters()
                .await
                .is_ok_and(|params| params.log_query_text);
            map_execute_show_error(err, sql, log_query_text)
        }
        rows => rows,
    }
}

/// Executes `sql` and returns rows as `Vec<Vec<(column_name, value)>>`, with
/// every failure propagated. For driver-internal statements such as the `ls`
/// behind XP-mode PUT/GET.
pub(crate) async fn execute_sql_rows(
    conn_ptr: &Arc<Mutex<Connection>>,
    sql: &str,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    execute_rows(conn_ptr, sql, None).await
}

async fn execute_rows(
    conn_ptr: &Arc<Mutex<Connection>>,
    sql: &str,
    show_cancel: ShowCancel,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    let (
        query_parameters,
        http_client,
        retry_policy,
        poll_retry_policy,
        prefetch_config,
        xp_backend,
        request_budget,
        cleanup_wait,
    ) = {
        let conn = conn_ptr.lock().await;
        let http_client = conn
            .http_client
            .clone()
            .context(ConnectionNotInitializedSnafu)?;
        let query_parameters = conn.query_transport_parameters().await?;
        let settings = conn.effective_settings();
        let prefetch_config = conn.prefetch_config().await;
        (
            query_parameters,
            http_client,
            RetryPolicy::query(&settings),
            RetryPolicy::query_result_fetch(&settings),
            prefetch_config,
            conn.xp_backend_arc().context(QuerySnafu)?,
            conn.request_timeout_budget(),
            conn.timeout_config.cleanup_wait,
        )
    };

    let sql_owned = sql.to_string();
    let query_input = QueryInput::new(sql_owned.clone());
    let request_id = uuid::Uuid::new_v4();
    let abort = RequestAbort::new(
        Arc::clone(conn_ptr),
        request_id,
        sql_owned.clone(),
        "metadata SHOW",
    );
    let cancellation = show_cancel.as_ref().map(|(scope, report)| (scope, report));

    let submit = Box::pin(async {
        let http_client = http_client.clone();
        let query_parameters = query_parameters.clone();
        let query_input = query_input.clone();
        let retry_policy = retry_policy.clone();
        let xp_backend = xp_backend.clone();
        let post = with_valid_session(conn_ptr, |token| {
            let http_client = http_client.clone();
            let query_parameters = query_parameters.clone();
            let query_input = query_input.clone();
            let retry_policy = retry_policy.clone();
            let xp_backend = xp_backend.clone();
            async move {
                match snowflake_query_with_client_detachable(
                    &http_client,
                    &query_parameters,
                    token.reveal(),
                    query_input,
                    QueryOptions {
                        retry_policy,
                        request_id: Some(request_id),
                        ..Default::default()
                    },
                    xp_backend.as_deref(),
                )
                .await
                {
                    DetachableQueryOutcome::Completed(result) => result.map(Ok),
                    DetachableQueryOutcome::Detached(detached_ctx) => Ok(Err(*detached_ctx)),
                }
            }
        });
        let posted = match request_budget
            .and_then(|budget| Some((budget, tokio::time::Instant::now().checked_add(budget)?)))
        {
            Some((budget, expires)) => match tokio::time::timeout_at(expires, post).await {
                Ok(result) => result,
                Err(_elapsed) => {
                    return Err(abort_after_timeout(
                        cancellation,
                        &abort,
                        wait_until(expires, cleanup_wait),
                        TimedOut {
                            budget,
                            statement_timeout: None,
                            request_id,
                        },
                    )
                    .await);
                }
            },
            None => post.await,
        };
        match posted {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(detached_ctx)) => {
                poll_until_complete(
                    conn_ptr,
                    &http_client,
                    &query_parameters,
                    &poll_retry_policy,
                    detached_ctx,
                    PollRefresh::ValidSession,
                )
                .await
            }
            Err(error) => Err(error),
        }
    });
    let response = match cancellation {
        Some((scope, report)) => scope.with_cleanup(abort.on_cancel(report), submit).await,
        None => submit.await,
    }?;

    // Reuse the canonical reader, which downloads and concatenates external
    // result chunks for every rowset shape (JSON/Arrow, single/multi-chunk).
    // Account-wide `SHOW OBJECTS` spills to external chunks; parsing only the
    // inline rowset here would silently drop most rows.
    let rowset_data = response.data.into_rowset_data();
    let (reader, _prefetch_stop) =
        super::query::read_batches(rowset_data, http_client, &prefetch_config, None, xp_backend)
            .await
            .map_err(|e| {
                InvalidArgumentSnafu {
                    argument: format!("SHOW result read failed: {e}"),
                }
                .build()
            })?;
    // The reader drains chunks via `blocking_recv`, which panics if polled on a
    // runtime worker; drain it on a blocking thread while downloads progress on
    // the async workers.
    let parsed = tokio::task::spawn_blocking(move || rows_from_reader(reader))
        .await
        .map_err(|e| {
            InvalidArgumentSnafu {
                argument: format!("SHOW reader join failed: {e}"),
            }
            .build()
        })??;
    if query_parameters.log_query_text {
        tracing::info!("SHOW query parsed {} rows: {sql_owned}", parsed.len());
    } else {
        tracing::debug!("SHOW query parsed {} rows", parsed.len());
    }
    Ok(parsed)
}

// ---------------------------------------------------------------------------
// SHOW response parsing
// ---------------------------------------------------------------------------

/// Drains a record-batch reader into rows of `(column_name, stringified_value)`.
/// Column names are read from each batch's schema so the producer (SHOW result
/// metadata) and consumer (`get_column`) never drift.
fn rows_from_reader(
    reader: Box<dyn RecordBatchReader + Send>,
) -> Result<Vec<Vec<(String, String)>>, ApiError> {
    let mut rows = Vec::new();
    for batch_result in reader {
        let batch = batch_result.context(ArrowParseSnafu)?;
        let names: Vec<String> = batch
            .schema()
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect();
        let col_count = names.len().min(batch.num_columns());
        for row_idx in 0..batch.num_rows() {
            let mut row = Vec::with_capacity(col_count);
            for (col_idx, name) in names.iter().enumerate().take(col_count) {
                let val =
                    cell_as_string(batch.column(col_idx).as_ref(), row_idx).unwrap_or_default();
                row.push((name.clone(), val));
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

fn cell_as_string(column: &dyn Array, row_idx: usize) -> Option<String> {
    if column.is_null(row_idx) {
        return None;
    }
    if let Some(array) = column.as_any().downcast_ref::<StringArray>() {
        return Some(array.value(row_idx).to_string());
    }
    if let Some(array) = column.as_any().downcast_ref::<LargeStringArray>() {
        return Some(array.value(row_idx).to_string());
    }
    if let Some(array) = column.as_any().downcast_ref::<TimestampMicrosecondArray>() {
        return Some(array.value(row_idx).to_string());
    }
    if let Some(array) = column.as_any().downcast_ref::<TimestampNanosecondArray>() {
        return Some(array.value(row_idx).to_string());
    }
    None
}

fn get_column<'a>(row: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let name_upper = name.to_uppercase();
    row.iter()
        .find(|(k, _)| k.to_uppercase() == name_upper)
        .map(|(_, v)| v.as_str())
}

// ---------------------------------------------------------------------------
// Arrow batch builders
// ---------------------------------------------------------------------------

fn build_metadata_batch(metadata: &[CatalogMetadata], depth: i32) -> Result<RecordBatch, ApiError> {
    match depth {
        DEPTH_CATALOGS => build_catalogs_batch(metadata),
        DEPTH_DB_SCHEMAS => build_schemas_batch(metadata),
        DEPTH_TABLES => build_tables_batch(metadata),
        DEPTH_COLUMNS => build_columns_batch(metadata),
        other => InvalidArgumentSnafu {
            argument: format!("GetObjects depth {other} is invalid (expected 1..=4)"),
        }
        .fail(),
    }
}

fn build_catalogs_batch(metadata: &[CatalogMetadata]) -> Result<RecordBatch, ApiError> {
    let schema = nested_get_objects_schema();
    let mut cat_builder = arrow::array::StringBuilder::new();
    for catalog in metadata {
        cat_builder.append_value(&catalog.catalog_name);
    }
    let cat_array: ArrayRef = Arc::new(cat_builder.finish());

    // catalog_db_schemas: all-null LargeList (CATALOGS depth doesn't populate schemas)
    let null_schemas = build_all_null_schema_list(metadata.len())?;

    RecordBatch::try_new(schema, vec![cat_array, null_schemas]).map_err(|e| {
        InvalidArgumentSnafu {
            argument: format!("Arrow error: {e}"),
        }
        .build()
    })
}

fn build_schemas_batch(metadata: &[CatalogMetadata]) -> Result<RecordBatch, ApiError> {
    let schema = nested_get_objects_schema();
    let mut cat_builder = arrow::array::StringBuilder::new();
    for catalog in metadata {
        cat_builder.append_value(&catalog.catalog_name);
    }
    let cat_array: ArrayRef = Arc::new(cat_builder.finish());

    let db_schemas_array = build_schema_list_array_null_tables(metadata)?;

    RecordBatch::try_new(schema, vec![cat_array, db_schemas_array]).map_err(|e| {
        InvalidArgumentSnafu {
            argument: format!("Arrow error: {e}"),
        }
        .build()
    })
}

fn build_tables_batch(metadata: &[CatalogMetadata]) -> Result<RecordBatch, ApiError> {
    let schema = nested_get_objects_schema();
    let mut cat_builder = arrow::array::StringBuilder::new();
    for catalog in metadata {
        cat_builder.append_value(&catalog.catalog_name);
    }
    let cat_array: ArrayRef = Arc::new(cat_builder.finish());

    let db_schemas_array = build_full_schema_list_array(metadata)?;

    RecordBatch::try_new(schema, vec![cat_array, db_schemas_array]).map_err(|e| {
        InvalidArgumentSnafu {
            argument: format!("Arrow error: {e}"),
        }
        .build()
    })
}
// ---------------------------------------------------------------------------
// Arrow array builder helpers
// ---------------------------------------------------------------------------

/// Builds an all-null `LargeList<Struct<schema_fields>>` with `count` entries.
fn build_all_null_schema_list(count: usize) -> Result<ArrayRef, ApiError> {
    // Empty-but-typed child struct: zero rows, but it must keep `schema_fields()`
    // so it matches the LargeList item type. `StructArray::new(fields, vec![], None)`
    // panics in Arrow 56 because an empty child-array vec can't carry a length.
    let child_typed = new_empty_array(&DataType::Struct(schema_fields()));

    let offsets = vec![0i64; count + 1];
    let null_buf = NullBuffer::new(arrow::buffer::BooleanBuffer::new(
        arrow::buffer::Buffer::from(vec![0u8; count.div_ceil(8)]),
        0,
        count,
    ));

    let list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(schema_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(offsets)),
        child_typed,
        Some(null_buf),
    );

    Ok(Arc::new(list))
}

/// Builds `LargeList<Struct<db_schema_name, db_schema_tables(null)>>` for DB_SCHEMAS depth.
fn build_schema_list_array_null_tables(metadata: &[CatalogMetadata]) -> Result<ArrayRef, ApiError> {
    let total_schemas: usize = metadata.iter().map(|c| c.db_schemas.len()).sum();
    let mut schema_names: Vec<&str> = Vec::with_capacity(total_schemas);
    let mut cat_offsets = Vec::with_capacity(metadata.len() + 1);
    cat_offsets.push(0i64);

    for catalog in metadata {
        for db_schema in &catalog.db_schemas {
            schema_names.push(&db_schema.db_schema_name);
        }
        cat_offsets
            .push(cat_offsets.last().copied().unwrap_or(0) + catalog.db_schemas.len() as i64);
    }

    // db_schema_tables: all-null LargeList per schema. Empty-but-typed child
    // struct (zero rows, retaining `table_fields()`); see build_all_null_schema_list.
    let table_struct_child = new_empty_array(&DataType::Struct(table_fields()));
    let sch_offsets = vec![0i64; total_schemas + 1];
    let tables_null = NullBuffer::new(arrow::buffer::BooleanBuffer::new(
        arrow::buffer::Buffer::from(vec![0u8; total_schemas.div_ceil(8)]),
        0,
        total_schemas,
    ));
    let tables_list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(table_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(sch_offsets)),
        table_struct_child,
        Some(tables_null),
    );

    let name_array: ArrayRef = Arc::new(StringArray::from(schema_names));
    let tables_array: ArrayRef = Arc::new(tables_list);
    let schemas_struct = StructArray::new(schema_fields(), vec![name_array, tables_array], None);

    let list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(schema_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(cat_offsets)),
        Arc::new(schemas_struct),
        None,
    );

    Ok(Arc::new(list))
}

/// Builds the full nested `LargeList<Struct<schema_fields>>` for TABLES depth.
fn build_full_schema_list_array(metadata: &[CatalogMetadata]) -> Result<ArrayRef, ApiError> {
    // Flatten all schemas across catalogs in the fetcher's established order.
    let total_schemas: usize = metadata.iter().map(|c| c.db_schemas.len()).sum();
    let total_tables: usize = metadata
        .iter()
        .flat_map(|c| &c.db_schemas)
        .map(|s| s.tables.len())
        .sum();

    let mut cat_offsets: Vec<i64> = Vec::with_capacity(metadata.len() + 1);
    cat_offsets.push(0);
    let mut sch_offsets: Vec<i64> = Vec::with_capacity(total_schemas + 1);
    sch_offsets.push(0);

    let mut all_schema_names: Vec<&str> = Vec::with_capacity(total_schemas);
    let mut all_table_names: Vec<&str> = Vec::with_capacity(total_tables);
    let mut all_table_types: Vec<&str> = Vec::with_capacity(total_tables);

    for catalog in metadata {
        for db_schema in &catalog.db_schemas {
            all_schema_names.push(&db_schema.db_schema_name);
            for table in &db_schema.tables {
                all_table_names.push(&table.table_name);
                all_table_types.push(table.table_type.map_or("", TableType::as_str));
            }
            sch_offsets
                .push(sch_offsets.last().copied().unwrap_or(0) + db_schema.tables.len() as i64);
        }
        cat_offsets
            .push(cat_offsets.last().copied().unwrap_or(0) + catalog.db_schemas.len() as i64);
    }

    // Build an empty columns list for each table.
    // table_columns uses the canonical column Struct shape so the schema
    // matches what DEPTH_COLUMNS returns.
    let empty_col_child = new_empty_array(&DataType::Struct(column_fields()));
    let cols_offsets = vec![0i64; total_tables + 1];
    let cols_list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(column_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(cols_offsets)),
        empty_col_child,
        None,
    );

    Ok(assemble_schema_list_array(
        all_schema_names,
        all_table_names,
        all_table_types,
        cat_offsets,
        sch_offsets,
        cols_list,
        total_tables,
    ))
}

/// Assemble the catalog→schema→table nested `LargeList<Struct<…>>` from prebuilt
/// per-level accumulators. Shared by [`build_full_schema_list_array`] (empty
/// `table_columns`) and [`build_full_columns_schema_list_array`] (populated
/// `table_columns`); `table_constraints` is always an empty Utf8 list.
///
/// Centralizing the struct assembly here means a new field on `table_fields()`
/// or `schema_fields()` is a single-site change. Each depth accumulates columns
/// separately to preserve its existing empty versus populated Arrow child.
fn assemble_schema_list_array<'a>(
    all_schema_names: Vec<&'a str>,
    all_table_names: Vec<&'a str>,
    all_table_types: Vec<&'a str>,
    cat_offsets: Vec<i64>,
    sch_offsets: Vec<i64>,
    table_columns_list: LargeListArray,
    total_tables: usize,
) -> ArrayRef {
    // table_constraints: empty Utf8 list per table.
    let empty_str_child = Arc::new(StringArray::from(Vec::<&str>::new())) as ArrayRef;
    let constraints_offsets = vec![0i64; total_tables + 1];
    let constraints_list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Utf8, true)),
        OffsetBuffer::new(ScalarBuffer::from(constraints_offsets)),
        empty_str_child,
        None,
    );

    let tables_struct = StructArray::new(
        table_fields(),
        vec![
            Arc::new(StringArray::from(all_table_names)) as ArrayRef,
            Arc::new(StringArray::from(all_table_types)) as ArrayRef,
            Arc::new(table_columns_list) as ArrayRef,
            Arc::new(constraints_list) as ArrayRef,
        ],
        None,
    );

    let schemas_struct = StructArray::new(
        schema_fields(),
        vec![
            Arc::new(StringArray::from(all_schema_names)) as ArrayRef,
            Arc::new(LargeListArray::new(
                Arc::new(Field::new("item", DataType::Struct(table_fields()), true)),
                OffsetBuffer::new(ScalarBuffer::from(sch_offsets)),
                Arc::new(tables_struct),
                None,
            )) as ArrayRef,
        ],
        None,
    );

    let cat_list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(schema_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(cat_offsets)),
        Arc::new(schemas_struct),
        None,
    );

    Arc::new(cat_list)
}

// ---------------------------------------------------------------------------
// COLUMNS depth
// ---------------------------------------------------------------------------

/// Parsed representation of the `data_type` JSON blob from SHOW COLUMNS.
/// Only the fields needed to reconstruct the canonical Arrow type-metadata are
/// captured; unknown fields are ignored (serde default).
#[derive(Debug, serde::Deserialize)]
struct ShowColumnDataType {
    #[serde(rename = "type")]
    type_: String,
    nullable: Option<bool>,
    precision: Option<i64>,
    scale: Option<i64>,
    #[serde(rename = "byteLength")]
    byte_length: Option<i64>,
    /// charLength (TEXT) — present in newer Snowflake responses.
    #[serde(rename = "charLength")]
    char_length: Option<i64>,
    /// length (TEXT) — legacy alias for charLength; used when charLength absent.
    length: Option<i64>,
}

/// Decoded canonical column descriptor — the sf_core representation of a
/// single SHOW COLUMNS row, with Snowflake-wire JSON fully parsed.
/// No raw JSON crosses into the `odbc` crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDescriptor {
    pub column_name: String,
    pub ordinal_position: i32,
    pub logical_type: String,
    pub precision: Option<i32>,
    pub scale: Option<i32>,
    pub char_length: Option<i64>,
    pub byte_length: Option<i64>,
    pub nullable: bool,
    pub column_def: Option<String>,
    pub remarks: Option<String>,
}

/// Decode the `data_type` JSON blob from SHOW COLUMNS into a `ColumnDescriptor`.
///
/// Three design points:
///
/// 1. **TEXT char length** — prefers `charLength` (present in modern Snowflake
///    responses); falls back to `length`, which is a legacy alias for the same
///    value used by older server versions. Non-TEXT types intentionally ignore
///    `length` because it carries different semantics there (e.g. byte-length
///    for BINARY vs. char-length for TEXT).
///
/// 2. **Parse failure** — on any JSON parse error (malformed blob, schema
///    change, exotic type not yet in the struct) the function returns
///    `logical_type = "UNKNOWN"` and `nullable = true` rather than propagating
///    an error. This lets the wrapper fall back gracefully for exotic types
///    (INTERVAL, VECTOR, GEOGRAPHY, GEOMETRY) whose `data_type` blobs may not
///    match the fields captured here; `SnowflakeFieldType::from_field` will
///    simply return an error for "UNKNOWN" and the column will map to NULL in
///    the ODBC output rather than poisoning the whole result set.
///
/// 3. **Precision/scale narrowing** — the JSON blob carries i64 values; we
///    narrow to i32 for the canonical struct. Snowflake's precision is at most
///    38 (FIXED) and scale at most 37, both well within i32::MAX, so this is
///    always in range in practice. A value that nonetheless overflows i32
///    degrades to `None` (unknown) via a checked conversion rather than
///    wrapping to a garbage number — handled in all builds, not just dev.
fn decode_data_type_json(
    json: &str,
    column_name: String,
    ordinal_position: i32,
    column_def: Option<String>,
    remarks: Option<String>,
) -> ColumnDescriptor {
    let dt: ShowColumnDataType = match serde_json::from_str(json) {
        Ok(v) => v,
        // See design point 2 above: preserve the column in an "unknown" state
        // rather than dropping it or surfacing an error to the ODBC caller.
        Err(_) => {
            return ColumnDescriptor {
                column_name,
                ordinal_position,
                logical_type: "UNKNOWN".to_string(),
                precision: None,
                scale: None,
                char_length: None,
                byte_length: None,
                nullable: true,
                column_def,
                remarks,
            };
        }
    };

    // Design point 1: prefer charLength; fall back to length for TEXT only.
    let char_length = dt.char_length.or_else(|| {
        dt.type_
            .eq_ignore_ascii_case("TEXT")
            .then_some(dt.length)
            .flatten()
    });

    ColumnDescriptor {
        column_name,
        ordinal_position,
        logical_type: dt.type_,
        // Design point 3: checked i64→i32 narrowing; overflow degrades to None
        // (unknown) in every build rather than wrapping to garbage.
        precision: dt.precision.and_then(|p| i32::try_from(p).ok()),
        scale: dt.scale.and_then(|s| i32::try_from(s).ok()),
        char_length,
        byte_length: dt.byte_length,
        nullable: dt.nullable.unwrap_or(true),
        column_def,
        remarks,
    }
}

async fn fetch_columns(
    conn_ptr: &Arc<Mutex<Connection>>,
    catalog_filter: Option<&str>,
    schema_filter: Option<&str>,
    table_name_filter: Option<&str>,
    column_name_filter: Option<&str>,
    show_cancel: ShowCancel,
) -> Result<Vec<CatalogMetadata>, ApiError> {
    // Empty string means "match nothing".
    if matches!(table_name_filter, Some("")) || matches!(column_name_filter, Some("")) {
        return Ok(Vec::new());
    }

    let exact_table = table_name_filter
        .and_then(like_pattern::is_exact)
        .filter(|s| !s.is_empty());
    let scopes = object_show_scopes(
        conn_ptr,
        catalog_filter,
        schema_filter,
        exact_table.as_deref(),
        show_cancel.clone(),
    )
    .await?;
    // Coarse column-name pushdown; build_like_clause handles None/"" → no LIKE.
    let col_like_clause = build_like_clause(column_name_filter);
    let rows = execute_scoped_show(
        conn_ptr,
        "SHOW COLUMNS",
        &col_like_clause,
        &scopes,
        show_cancel,
    )
    .await?;

    // Group columns by (catalog, schema, table), preserving SHOW row order for
    // ordinal_position assignment. BTreeMap gives deterministic lexicographic sort.
    let mut by_cat_sch_tbl: BTreeMap<
        String,
        BTreeMap<String, BTreeMap<String, Vec<ColumnDescriptor>>>,
    > = BTreeMap::new();

    for row in &rows {
        let db_name = match get_column(row, "database_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let sch_name = match get_column(row, "schema_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let tbl_name = match get_column(row, "table_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let col_name = match get_column(row, "column_name") {
            Some(n) => n.to_string(),
            None => continue,
        };
        let data_type_json = get_column(row, "data_type").unwrap_or("{}");
        let column_def = get_column(row, "default")
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());
        let remarks = get_column(row, "comment")
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty());

        // Client-side filters.
        if let Some(pattern) = catalog_filter
            && !like_pattern::matches(pattern, &db_name)
        {
            continue;
        }
        if let Some(pattern) = schema_filter
            && !like_pattern::matches(pattern, &sch_name)
        {
            continue;
        }
        if let Some(pattern) = table_name_filter
            && !like_pattern::matches(pattern, &tbl_name)
        {
            continue;
        }
        if let Some(pattern) = column_name_filter
            && !like_pattern::matches(pattern, &col_name)
        {
            continue;
        }

        // Ordinal position = 1-based index within this (db, schema, table) group.
        let table_cols = by_cat_sch_tbl
            .entry(db_name)
            .or_default()
            .entry(sch_name)
            .or_default()
            .entry(tbl_name)
            .or_default();
        let ordinal_position = (table_cols.len() + 1) as i32;

        let descriptor = decode_data_type_json(
            data_type_json,
            col_name,
            ordinal_position,
            column_def,
            remarks,
        );
        table_cols.push(descriptor);
    }

    Ok(by_cat_sch_tbl
        .into_iter()
        .map(|(catalog_name, schemas)| CatalogMetadata {
            catalog_name,
            db_schemas: schemas
                .into_iter()
                .map(|(db_schema_name, tables)| DbSchemaMetadata {
                    db_schema_name,
                    tables: tables
                        .into_iter()
                        .map(|(table_name, columns)| TableMetadata {
                            table_name,
                            table_type: None,
                            columns,
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect())
}

fn build_columns_batch(metadata: &[CatalogMetadata]) -> Result<RecordBatch, ApiError> {
    let schema = nested_get_objects_schema();
    let mut cat_builder = arrow::array::StringBuilder::new();
    for catalog in metadata {
        cat_builder.append_value(&catalog.catalog_name);
    }
    let cat_array: ArrayRef = Arc::new(cat_builder.finish());

    let db_schemas_array = build_full_columns_schema_list_array(metadata)?;

    let batch =
        RecordBatch::try_new(schema, vec![cat_array, db_schemas_array]).context(ArrowParseSnafu)?;
    Ok(batch)
}

/// Builds the full nested `LargeList<Struct<schema_fields>>` for COLUMNS depth,
/// where `table_columns` is populated with real `ColumnDescriptor` data.
fn build_full_columns_schema_list_array(
    metadata: &[CatalogMetadata],
) -> Result<ArrayRef, ApiError> {
    let total_schemas: usize = metadata.iter().map(|c| c.db_schemas.len()).sum();
    let total_tables: usize = metadata
        .iter()
        .flat_map(|c| &c.db_schemas)
        .map(|s| s.tables.len())
        .sum();
    let total_columns: usize = metadata
        .iter()
        .flat_map(|c| &c.db_schemas)
        .flat_map(|s| &s.tables)
        .map(|t| t.columns.len())
        .sum();

    let mut cat_offsets: Vec<i64> = Vec::with_capacity(metadata.len() + 1);
    cat_offsets.push(0);
    let mut sch_offsets: Vec<i64> = Vec::with_capacity(total_schemas + 1);
    sch_offsets.push(0);
    let mut tbl_offsets: Vec<i64> = Vec::with_capacity(total_tables + 1);
    tbl_offsets.push(0);

    let mut all_schema_names: Vec<&str> = Vec::with_capacity(total_schemas);
    let mut all_table_names: Vec<&str> = Vec::with_capacity(total_tables);
    let mut all_table_types: Vec<&str> = Vec::with_capacity(total_tables);

    // Column-level accumulators (one entry per column across all tables).
    let mut col_names: Vec<Option<&str>> = Vec::with_capacity(total_columns);
    let mut col_ordinals: Vec<i32> = Vec::with_capacity(total_columns);
    let mut col_logical_types: Vec<Option<&str>> = Vec::with_capacity(total_columns);
    let mut col_precisions: Vec<Option<i32>> = Vec::with_capacity(total_columns);
    let mut col_scales: Vec<Option<i32>> = Vec::with_capacity(total_columns);
    let mut col_char_lengths: Vec<Option<i64>> = Vec::with_capacity(total_columns);
    let mut col_byte_lengths: Vec<Option<i64>> = Vec::with_capacity(total_columns);
    let mut col_nullables: Vec<bool> = Vec::with_capacity(total_columns);
    let mut col_defs: Vec<Option<&str>> = Vec::with_capacity(total_columns);
    let mut col_remarks_vec: Vec<Option<&str>> = Vec::with_capacity(total_columns);

    for catalog in metadata {
        for db_schema in &catalog.db_schemas {
            all_schema_names.push(&db_schema.db_schema_name);
            for table in &db_schema.tables {
                all_table_names.push(&table.table_name);
                all_table_types.push(""); // TABLE_TYPE not populated for DEPTH_COLUMNS
                for col in &table.columns {
                    col_names.push(Some(col.column_name.as_str()));
                    col_ordinals.push(col.ordinal_position);
                    col_logical_types.push(Some(col.logical_type.as_str()));
                    col_precisions.push(col.precision);
                    col_scales.push(col.scale);
                    col_char_lengths.push(col.char_length);
                    col_byte_lengths.push(col.byte_length);
                    col_nullables.push(col.nullable);
                    col_defs.push(col.column_def.as_deref());
                    col_remarks_vec.push(col.remarks.as_deref());
                }
                tbl_offsets
                    .push(tbl_offsets.last().copied().unwrap_or(0) + table.columns.len() as i64);
            }
            sch_offsets
                .push(sch_offsets.last().copied().unwrap_or(0) + db_schema.tables.len() as i64);
        }
        cat_offsets
            .push(cat_offsets.last().copied().unwrap_or(0) + catalog.db_schemas.len() as i64);
    }

    // Build the column struct array.
    let cols_struct = StructArray::new(
        column_fields(),
        vec![
            Arc::new(StringArray::from(col_names)) as ArrayRef,
            Arc::new(Int32Array::from(col_ordinals)) as ArrayRef,
            Arc::new(StringArray::from(col_logical_types)) as ArrayRef,
            Arc::new(Int32Array::from(col_precisions)) as ArrayRef,
            Arc::new(Int32Array::from(col_scales)) as ArrayRef,
            Arc::new(Int64Array::from(col_char_lengths)) as ArrayRef,
            Arc::new(Int64Array::from(col_byte_lengths)) as ArrayRef,
            Arc::new(BooleanArray::from(col_nullables)) as ArrayRef,
            Arc::new(StringArray::from(col_defs)) as ArrayRef,
            Arc::new(StringArray::from(col_remarks_vec)) as ArrayRef,
        ],
        None,
    );

    // table_columns: LargeList over the populated column struct.
    let cols_list = LargeListArray::new(
        Arc::new(Field::new("item", DataType::Struct(column_fields()), true)),
        OffsetBuffer::new(ScalarBuffer::from(tbl_offsets)),
        Arc::new(cols_struct),
        None,
    );

    Ok(assemble_schema_list_array(
        all_schema_names,
        all_table_names,
        all_table_types,
        cat_offsets,
        sch_offsets,
        cols_list,
        total_tables,
    ))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::snowflake::{QueryIds, RestError, SessionTokens};
    use arrow::ipc::reader::StreamReader;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn get_objects_request(conn_handle: Handle, depth: i32) -> GetObjectsRequest {
        GetObjectsRequest {
            conn_handle,
            depth,
            catalog: None,
            db_schema: None,
            table_name: None,
            table_type: vec![],
            column_name: None,
        }
    }

    async fn mock_get_objects_connection(server: &MockServer) -> (DatabaseDriverV1, Handle) {
        let driver = DatabaseDriverV1::new();
        let conn_handle = driver.connection_new();
        let conn_ptr = driver.connections.get_obj(conn_handle).unwrap();
        let mut conn = conn_ptr.lock().await;
        conn.http_client = Some(reqwest::Client::new());
        conn.server_url = Some(server.uri());
        conn.client_info = Some(crate::config::rest_parameters::test_fixtures::test_client_info());
        *conn.tokens.write().await = Some(SessionTokens {
            session_token: "test-session-token".into(),
            master_token: "test-master-token".into(),
            session_id: Some(1),
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        });
        drop(conn);
        (driver, conn_handle)
    }

    async fn mount_show_rows(
        server: &MockServer,
        sql: &'static str,
        names: &[&str],
        rows: serde_json::Value,
        calls: u64,
    ) {
        let rowtype: Vec<_> = names
            .iter()
            .map(|name| serde_json::json!({"name": name, "type": "TEXT", "nullable": true}))
            .collect();
        let total = rows.as_array().unwrap().len();
        Mock::given(method("POST"))
            .and(path("/queries/v1/query-request"))
            .and(move |request: &wiremock::Request| {
                let Ok(body) = serde_json::from_slice::<serde_json::Value>(&request.body) else {
                    return false;
                };
                body["sqlText"].as_str() == Some(sql)
            })
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "success": true,
                "data": {
                    "queryId": "show-metadata",
                    "queryResultFormat": "json",
                    "rowtype": rowtype,
                    "rowset": rows,
                    "total": total
                }
            })))
            .expect(calls)
            .mount(server)
            .await;
    }

    // --- Schema contract ---

    #[test]
    fn nested_schema_has_expected_fields() {
        let schema = nested_get_objects_schema();
        assert_eq!(schema.fields().len(), 2);
        assert_eq!(schema.field(0).name(), FIELD_CATALOG_NAME);
        assert_eq!(schema.field(1).name(), FIELD_CATALOG_DB_SCHEMAS);

        // catalog_db_schemas is a LargeList
        let schemas_field = schema.field(1);
        assert!(matches!(schemas_field.data_type(), DataType::LargeList(_)));

        // Inner struct must have db_schema_name and db_schema_tables
        if let DataType::LargeList(item_field) = schemas_field.data_type() {
            if let DataType::Struct(schema_struct_fields) = item_field.data_type() {
                let names: Vec<&str> = schema_struct_fields
                    .iter()
                    .map(|f| f.name().as_str())
                    .collect();
                assert!(names.contains(&FIELD_DB_SCHEMA_NAME));
                assert!(names.contains(&FIELD_DB_SCHEMA_TABLES));
            } else {
                panic!("Expected Struct inside LargeList");
            }
        }
    }

    #[test]
    fn nested_schema_table_struct_has_expected_fields() {
        let schema = nested_get_objects_schema();
        let schemas_list = schema.field(1);
        if let DataType::LargeList(item) = schemas_list.data_type()
            && let DataType::Struct(schema_struct_fields) = item.data_type()
        {
            let tables_field = schema_struct_fields
                .iter()
                .find(|f| f.name() == FIELD_DB_SCHEMA_TABLES)
                .expect("db_schema_tables field missing");
            if let DataType::LargeList(table_item) = tables_field.data_type()
                && let DataType::Struct(tbl_fields) = table_item.data_type()
            {
                let names: Vec<&str> = tbl_fields.iter().map(|f| f.name().as_str()).collect();
                assert!(names.contains(&FIELD_TABLE_NAME));
                assert!(names.contains(&FIELD_TABLE_TYPE));
                assert!(names.contains(&FIELD_TABLE_COLUMNS));
                assert!(names.contains(&FIELD_TABLE_CONSTRAINTS));
                return;
            }
        }
        panic!("Unexpected schema shape");
    }

    // --- kind → TABLE_TYPE normalization ---

    #[test]
    fn kind_normalization_table_family() {
        for kind in &[
            "TABLE",
            "table",
            "TRANSIENT TABLE",
            "TEMPORARY TABLE",
            "EXTERNAL TABLE",
            "ICEBERG TABLE",
            "EVENT TABLE",
            "HYBRID TABLE",
            "MATERIALIZED TABLE",
        ] {
            assert_eq!(normalize_kind(kind), TableType::Table, "kind={kind}");
        }
    }

    #[test]
    fn kind_normalization_view_family() {
        for kind in &["VIEW", "view", "MATERIALIZED VIEW", "SECURE VIEW"] {
            assert_eq!(normalize_kind(kind), TableType::View, "kind={kind}");
        }
    }

    #[test]
    fn kind_normalization_unknown_defaults_to_table() {
        assert_eq!(normalize_kind("DYNAMIC TABLE"), TableType::Table);
        assert_eq!(normalize_kind("SOMETHING_UNKNOWN"), TableType::Table);
    }

    // --- table_type normalization ---

    #[test]
    fn table_type_empty_list_means_all() {
        assert_eq!(normalize_table_types(&[]), TableTypeFilter::All);
    }

    #[test]
    fn table_type_percent_means_all() {
        assert_eq!(
            normalize_table_types(&["%".to_string()]),
            TableTypeFilter::All
        );
    }

    #[test]
    fn table_type_explicit_table_and_view() {
        assert_eq!(
            normalize_table_types(&["TABLE".to_string(), "VIEW".to_string()]),
            TableTypeFilter::Explicit(vec![TableType::Table, TableType::View])
        );
    }

    #[test]
    fn table_type_case_insensitive_normalization() {
        let filter = normalize_table_types(&["table".to_string()]);
        assert_eq!(filter, TableTypeFilter::Explicit(vec![TableType::Table]));
    }

    #[test]
    fn table_type_unsupported_type_yields_unsupported() {
        let filter = normalize_table_types(&["BASE TABLE".to_string()]);
        assert_eq!(filter, TableTypeFilter::Unsupported);
        let filter = normalize_table_types(&["SYNONYM".to_string()]);
        assert_eq!(filter, TableTypeFilter::Unsupported);
    }

    #[test]
    fn table_type_comma_separated_unsupported_if_no_table_or_view() {
        let filter = normalize_table_types(&["SYSTEM TABLE".to_string(), "SYNONYM".to_string()]);
        assert_eq!(filter, TableTypeFilter::Unsupported);
    }

    #[test]
    fn exact_names_select_the_narrowest_show_scope() {
        assert_eq!(scope_for_exact_names(None, None, None), "IN ACCOUNT");
        assert_eq!(
            scope_for_exact_names(Some("DB"), None, None),
            "IN DATABASE \"DB\""
        );
        assert_eq!(
            scope_for_exact_names(Some("DB"), Some("SCH"), None),
            "IN SCHEMA \"DB\".\"SCH\""
        );
        assert_eq!(
            scope_for_exact_names(Some("D\"B"), Some("S\"CH"), Some("T\"BL")),
            "IN TABLE \"D\"\"B\".\"S\"\"CH\".\"T\"\"BL\""
        );
        assert_eq!(
            scope_for_exact_names(Some("DB"), None, Some("T")),
            "IN DATABASE \"DB\""
        );
        assert_eq!(
            scope_for_exact_names(None, Some("SCH"), Some("T")),
            "IN ACCOUNT"
        );
        assert_eq!(
            scope_for_exact_names(Some(""), Some("SCH"), None),
            "IN ACCOUNT"
        );
    }

    #[test]
    fn wildcard_names_resolve_to_schema_scoped_show_without_changing_matches() {
        // `_` matches the X in ADBCXTESTING; both matching schemas need
        // separate SHOW scopes, while OTHER.PUBLIC remains excluded.
        let rows = vec![
            vec![
                ("database_name".to_string(), "ADBC_TESTING".to_string()),
                ("name".to_string(), "ADBC_TESTING".to_string()),
            ],
            vec![
                ("database_name".to_string(), "ADBCXTESTING".to_string()),
                ("name".to_string(), "ADBCXTESTING".to_string()),
            ],
            vec![
                ("database_name".to_string(), "OTHER".to_string()),
                ("name".to_string(), "PUBLIC".to_string()),
            ],
        ];
        assert_eq!(like_pattern::is_exact("ADBC_TESTING"), None);
        let selected = schema_names_from_rows(&rows, Some("ADBC_TESTING"), Some("ADBC_TESTING"));
        assert_eq!(
            selected,
            BTreeMap::from([
                ("ADBC_TESTING".to_string(), vec!["ADBC_TESTING".to_string()]),
                ("ADBCXTESTING".to_string(), vec!["ADBCXTESTING".to_string()]),
            ])
        );
        let scopes = scopes_for_schemas(&selected, None);
        assert_eq!(
            scopes,
            vec![
                "IN SCHEMA \"ADBCXTESTING\".\"ADBCXTESTING\"",
                "IN SCHEMA \"ADBC_TESTING\".\"ADBC_TESTING\"",
            ]
        );
        assert_eq!(
            format_show_sql("SHOW COLUMNS", "", &scopes[0]),
            "SHOW COLUMNS IN SCHEMA \"ADBCXTESTING\".\"ADBCXTESTING\""
        );
        assert_eq!(
            format_show_sql("SHOW OBJECTS", "LIKE 'T%'", &scopes[1]),
            "SHOW OBJECTS LIKE 'T%' IN SCHEMA \"ADBC_TESTING\".\"ADBC_TESTING\""
        );
    }

    #[test]
    fn exact_table_in_resolved_schema_uses_table_scope_for_columns() {
        let schemas =
            BTreeMap::from([("ADBC_TESTING".to_string(), vec!["ADBCXTESTING".to_string()])]);
        assert_eq!(
            scopes_for_schemas(&schemas, Some("T\"BL")),
            vec!["IN TABLE \"ADBC_TESTING\".\"ADBCXTESTING\".\"T\"\"BL\""]
        );
        assert_eq!(
            scopes_for_schemas(&schemas, None),
            vec!["IN SCHEMA \"ADBC_TESTING\".\"ADBCXTESTING\""]
        );
    }

    #[test]
    fn multiple_schemas_keep_stable_scope_order() {
        let schemas = BTreeMap::from([
            ("Z_DB".to_string(), vec!["B".to_string(), "C".to_string()]),
            (
                "A_DB".to_string(),
                (0..6).map(|n| format!("S{n}")).collect(),
            ),
        ]);
        let scopes = scopes_for_schemas(&schemas, None);
        assert_eq!(scopes.len(), 8);
        assert_eq!(scopes[0], "IN SCHEMA \"A_DB\".\"S0\"");
        assert_eq!(scopes[7], "IN SCHEMA \"Z_DB\".\"C\"");
    }

    #[test]
    fn many_schemas_stay_scoped_instead_of_scanning_database() {
        let schemas = BTreeMap::from([(
            "MY_DB".to_string(),
            (0..16).map(|n| format!("SCHEMA_{n:02}")).collect(),
        )]);
        assert_eq!(
            scopes_for_schemas(&schemas, None),
            (0..16)
                .map(|n| format!("IN SCHEMA \"MY_DB\".\"SCHEMA_{n:02}\""))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn many_databases_stay_scoped_instead_of_scanning_account() {
        let catalogs = (0..12).map(|n| format!("DB_{n:02}")).collect::<Vec<_>>();
        let schemas = catalogs
            .iter()
            .map(|cat| (cat.clone(), vec!["SCHEMA".to_string()]))
            .collect();
        assert_eq!(
            scopes_for_schemas(&schemas, None),
            catalogs
                .iter()
                .map(|cat| format!("IN SCHEMA \"{cat}\".\"SCHEMA\""))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            schema_lookup_scopes(Some("DB_%"), Some(&catalogs)),
            catalogs
                .iter()
                .map(|cat| format!("IN DATABASE \"{cat}\""))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn no_resolved_scopes_issue_no_deeper_show() {
        assert!(scopes_for_schemas(&BTreeMap::new(), None).is_empty());
        assert!(schema_lookup_scopes(Some("NO_MATCH%"), Some(&[])).is_empty());
    }

    #[test]
    fn schema_discovery_uses_resolved_databases_and_escapes_names() {
        let catalogs = vec!["A\"B".to_string(), "C".to_string()];
        assert_eq!(
            schema_lookup_scopes(Some("%"), Some(&catalogs)),
            vec!["IN DATABASE \"A\"\"B\"", "IN DATABASE \"C\""]
        );
        assert_eq!(
            schema_lookup_scopes(Some("MY\\_DB"), None),
            vec!["IN DATABASE \"MY_DB\""]
        );
    }

    #[test]
    fn map_execute_show_error_propagates_other_errors_regardless_of_sql_state() {
        use snafu::IntoError;
        for sql_state in ["02000", "42000", "42S02"] {
            for code in [Some(1003), None] {
                let err = QuerySnafu.into_error(RestError::QueryFailed {
                    message: "syntax error".to_string(),
                    code,
                    sql_state: Some(sql_state.to_string()),
                    query_context: None,
                    ids: QueryIds::default(),
                    location: snafu::Location::new("test", 1, 1),
                });
                let err = map_execute_show_error(err, "SHOW TABLES", false).unwrap_err();
                let ApiError::Query { source, .. } = err else {
                    panic!("expected the original query error");
                };
                assert!(matches!(
                    source.as_ref(),
                    RestError::QueryFailed { code: actual, .. } if *actual == code
                ));
            }
        }
    }

    #[test]
    fn map_execute_show_error_propagates_non_not_found_errors() {
        use snafu::IntoError;
        let err = QuerySnafu.into_error(RestError::QueryFailed {
            message: "permission denied".to_string(),
            code: Some(3001),
            sql_state: Some("42501".to_string()),
            query_context: None,
            ids: QueryIds::default(),
            location: snafu::Location::new("test", 1, 1),
        });
        assert!(map_execute_show_error(err, "SHOW TABLES", false).is_err());
    }

    #[test]
    fn map_execute_show_error_swallows_not_found_codes_with_any_sql_state() {
        use snafu::IntoError;
        for code in [2003, 2043, 3030] {
            for sql_state in [Some("42S02"), Some("42000"), Some("02000"), None] {
                let err = QuerySnafu.into_error(RestError::QueryFailed {
                    message: "does not exist".to_string(),
                    code: Some(code),
                    sql_state: sql_state.map(str::to_string),
                    query_context: None,
                    ids: QueryIds::default(),
                    location: snafu::Location::new("test", 1, 1),
                });
                assert!(
                    map_execute_show_error(err, "SHOW TABLES", false)
                        .unwrap()
                        .is_empty()
                );
            }
        }
    }

    #[test]
    fn map_execute_show_error_classifies_xp_backend_vendor_codes() {
        use snafu::IntoError;
        for code in [2003, 2043, 3030, 1003, 3001] {
            let err = QuerySnafu.into_error(RestError::Backend {
                source: crate::xp_backend::BackendError::new(code, "SHOW failed"),
                location: snafu::Location::new("test", 1, 1),
            });
            let result = map_execute_show_error(err, "SHOW TABLES", false);
            if matches!(code, 2003 | 2043 | 3030) {
                assert!(result.unwrap().is_empty());
            } else {
                assert_eq!(result.unwrap_err().vendor_code(), Some(code));
            }
        }
    }

    #[tokio::test]
    async fn missing_show_scope_keeps_other_rows_but_unrelated_errors_fail() {
        use snafu::IntoError;

        let error = |code, sql_state: &str, message: &str| {
            QuerySnafu.into_error(RestError::QueryFailed {
                message: message.to_string(),
                code: Some(code),
                sql_state: Some(sql_state.to_string()),
                query_context: None,
                ids: QueryIds::default(),
                location: snafu::Location::new("test", 1, 1),
            })
        };
        let found = vec![vec![("name".to_string(), "SURVIVING_TABLE".to_string())]];
        let missing = map_execute_show_error(
            error(2003, "42S02", "object does not exist or not authorized"),
            "SHOW COLUMNS IN SCHEMA \"DB\".\"DROPPED\"",
            false,
        );
        let rows = futures::future::try_join_all([
            std::future::ready(missing),
            std::future::ready(Ok(found.clone())),
        ])
        .await
        .unwrap();
        assert_eq!(rows.into_iter().flatten().collect::<Vec<_>>(), found);

        let other = map_execute_show_error(
            error(3001, "42501", "permission denied"),
            "SHOW COLUMNS IN SCHEMA \"DB\".\"NOT_PERMITTED\"",
            false,
        );
        assert!(
            futures::future::try_join_all([
                std::future::ready(Ok(found)),
                std::future::ready(other),
            ])
            .await
            .is_err()
        );
    }

    #[test]
    fn empty_table_name_pattern_matches_nothing() {
        assert!(!like_pattern::matches("", "BASICTABLE"));
    }

    // --- Synthetic result-set round-trip ---

    #[test]
    fn register_arrow_batch_round_trips_schema_and_rows() {
        use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

        let schema = nested_get_objects_schema();
        let empty_batch = RecordBatch::new_empty(schema.clone());

        // Serialize to Arrow IPC and base64 (the same path as register_arrow_batch_as_result_set)
        use arrow::ipc::writer::StreamWriter;
        let mut buf = Vec::new();
        {
            let mut writer = StreamWriter::try_new(&mut buf, &schema).unwrap();
            writer.write(&empty_batch).unwrap();
            writer.finish().unwrap();
        }

        // Read back
        let decoded = BASE64.decode(BASE64.encode(&buf)).unwrap();
        let mut reader = StreamReader::try_new(std::io::Cursor::new(&decoded), None).unwrap();
        let rt_schema = reader.schema();

        // Schema must match exactly
        assert_eq!(rt_schema.field(0).name(), FIELD_CATALOG_NAME);
        assert_eq!(rt_schema.field(1).name(), FIELD_CATALOG_DB_SCHEMAS);
        assert_eq!(rt_schema.fields().len(), schema.fields().len());

        // Empty batch: no records
        assert!(reader.next().is_none() || reader.next().is_none());
    }

    #[test]
    fn format_show_sql_like_precedes_scope() {
        assert_eq!(
            format_show_sql("SHOW OBJECTS", "LIKE 'T%'", "IN SCHEMA \"DB\".\"SCH\""),
            "SHOW OBJECTS LIKE 'T%' IN SCHEMA \"DB\".\"SCH\""
        );
        assert_eq!(
            format_show_sql("SHOW TABLES", "", "IN DATABASE \"DB\""),
            "SHOW TABLES IN DATABASE \"DB\""
        );
    }

    #[test]
    fn build_like_clause_none_yields_empty_string() {
        assert_eq!(build_like_clause(None), "");
    }

    #[test]
    fn build_like_clause_escape_free_pattern_is_pushed_to_server() {
        let clause = build_like_clause(Some("MY%TABLE"));
        assert!(clause.starts_with("LIKE '"));
        assert!(clause.contains("MY%TABLE"));
    }

    #[test]
    fn build_like_clause_escape_pattern_pushes_stripped_coarse_pattern() {
        let clause = build_like_clause(Some("MY\\_TABLE"));
        assert_eq!(clause, "LIKE 'MY_TABLE'");
    }

    #[test]
    fn build_like_clause_escaped_percent_pushes_stripped_pattern() {
        let clause = build_like_clause(Some("100\\%"));
        assert_eq!(clause, "LIKE '100%'");
    }

    #[test]
    fn escape_show_like_doubles_backslash_before_quoting() {
        // A literal backslash must be doubled so it cannot escape the wrapping
        // single quote. `\` first, then `'`.
        assert_eq!(escape_show_like("AB\\"), "AB\\\\");
        assert_eq!(escape_show_like("a\\b"), "a\\\\b");
        assert_eq!(escape_show_like("o'brien"), "o\\'brien");
        // Backslash adjacent to a quote stays well-formed: `\` -> `\\`, then `'` -> `\'`.
        assert_eq!(escape_show_like("a\\'b"), "a\\\\\\'b");
    }

    #[test]
    fn build_like_clause_trailing_backslash_yields_well_formed_sql() {
        // Regression: a pattern ending in a lone backslash (e.g. table_name `AB\`)
        // survives strip_escapes_for_show_like, and must not escape the closing
        // quote. Expected SQL is `LIKE 'AB\\'` (one logical trailing backslash).
        let clause = build_like_clause(Some("AB\\"));
        assert_eq!(clause, "LIKE 'AB\\\\'");
        // The quote count is balanced (open + close only), proving the literal
        // is terminated rather than running past the closing quote.
        assert_eq!(clause.matches('\'').count(), 2);
    }

    #[tokio::test]
    async fn rows_from_reader_round_trip() {
        use crate::chunks::single_chunk_reader;
        use arrow::ipc::writer::StreamWriter;
        use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

        let schema = Arc::new(Schema::new(vec![
            Field::new("name", DataType::Utf8, true),
            Field::new("database_name", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(vec!["MY_TABLE"])) as ArrayRef,
                Arc::new(StringArray::from(vec!["DB"])) as ArrayRef,
            ],
        )
        .unwrap();

        let mut buf = Vec::new();
        {
            let mut writer = StreamWriter::try_new(&mut buf, &schema).unwrap();
            writer.write(&batch).unwrap();
            writer.finish().unwrap();
        }
        let chunk_base64 = BASE64.encode(&buf);
        let reader = single_chunk_reader(chunk_base64, None).await.unwrap();
        let rows = rows_from_reader(reader).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0].1, "MY_TABLE");
        assert_eq!(rows[0][1].1, "DB");
    }

    // --- decode_data_type_json ---

    #[test]
    fn decoder_fixed_type() {
        let json = r#"{"type":"FIXED","nullable":true,"fixed":true,"precision":38,"scale":0}"#;
        let d = decode_data_type_json(json, "ID".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "FIXED");
        assert_eq!(d.precision, Some(38));
        assert_eq!(d.scale, Some(0));
        assert!(d.nullable);
        assert_eq!(d.char_length, None);
        assert_eq!(d.byte_length, None);
    }

    #[test]
    fn decoder_text_type_char_length_preferred() {
        let json = r#"{"type":"TEXT","nullable":false,"precision":16777216,"scale":0,"length":16777216,"byteLength":16777216,"charLength":16777216}"#;
        let d = decode_data_type_json(json, "NAME".to_string(), 2, None, None);
        assert_eq!(d.logical_type, "TEXT");
        assert_eq!(d.char_length, Some(16777216));
        assert_eq!(d.byte_length, Some(16777216));
        assert!(!d.nullable);
    }

    #[test]
    fn decoder_text_type_falls_back_to_length() {
        let json = r#"{"type":"TEXT","nullable":true,"length":255}"#;
        let d = decode_data_type_json(json, "C".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "TEXT");
        assert_eq!(d.char_length, Some(255));
    }

    #[test]
    fn decoder_boolean_type() {
        let json = r#"{"type":"BOOLEAN","nullable":true}"#;
        let d = decode_data_type_json(json, "FLAG".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "BOOLEAN");
        assert_eq!(d.precision, None);
        assert_eq!(d.scale, None);
    }

    #[test]
    fn decoder_real_type() {
        let json = r#"{"type":"REAL","nullable":false}"#;
        let d = decode_data_type_json(json, "PRICE".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "REAL");
        assert!(!d.nullable);
    }

    #[test]
    fn decoder_timestamp_ntz() {
        let json = r#"{"type":"TIMESTAMP_NTZ","nullable":true,"precision":0,"scale":9}"#;
        let d = decode_data_type_json(json, "TS".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "TIMESTAMP_NTZ");
        assert_eq!(d.scale, Some(9));
    }

    #[test]
    fn decoder_unknown_json_produces_unknown_logical_type() {
        let d = decode_data_type_json("not valid json{{", "X".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "UNKNOWN");
        assert!(d.nullable);
    }

    #[test]
    fn decoder_overflowing_precision_and_scale_degrade_to_none() {
        // precision/scale beyond i32::MAX must not wrap to a garbage i32 in
        // release builds — the checked narrowing yields None (unknown) instead.
        let json = r#"{"type":"FIXED","nullable":true,"precision":9999999999,"scale":9999999999}"#;
        let d = decode_data_type_json(json, "BIG".to_string(), 1, None, None);
        assert_eq!(d.logical_type, "FIXED");
        assert_eq!(d.precision, None);
        assert_eq!(d.scale, None);
    }

    #[test]
    fn decoder_preserves_ordinal_and_identity() {
        let json = r#"{"type":"FIXED","nullable":true,"precision":10,"scale":2}"#;
        let d = decode_data_type_json(
            json,
            "AMT".to_string(),
            5,
            Some("0".to_string()),
            Some("doc".to_string()),
        );
        assert_eq!(d.column_name, "AMT");
        assert_eq!(d.ordinal_position, 5);
        assert_eq!(d.column_def, Some("0".to_string()));
        assert_eq!(d.remarks, Some("doc".to_string()));
    }

    // --- columns schema shape ---

    #[test]
    fn table_columns_field_is_struct_list() {
        let fields = table_fields();
        let cols_field = fields
            .iter()
            .find(|f| f.name() == FIELD_TABLE_COLUMNS)
            .expect("table_columns missing");
        if let DataType::LargeList(item) = cols_field.data_type() {
            assert!(
                matches!(item.data_type(), DataType::Struct(_)),
                "table_columns item should be Struct, got {:?}",
                item.data_type()
            );
        } else {
            panic!(
                "table_columns should be LargeList, got {:?}",
                cols_field.data_type()
            );
        }
    }

    #[test]
    fn column_struct_has_expected_fields() {
        let fields = column_fields();
        let names: Vec<&str> = fields.iter().map(|f| f.name().as_str()).collect();
        assert!(names.contains(&FIELD_COLUMN_NAME));
        assert!(names.contains(&FIELD_COLUMN_ORDINAL_POSITION));
        assert!(names.contains(&FIELD_COLUMN_LOGICAL_TYPE));
        assert!(names.contains(&FIELD_COLUMN_PRECISION));
        assert!(names.contains(&FIELD_COLUMN_SCALE));
        assert!(names.contains(&FIELD_COLUMN_CHAR_LENGTH));
        assert!(names.contains(&FIELD_COLUMN_BYTE_LENGTH));
        assert!(names.contains(&FIELD_COLUMN_NULLABLE));
        assert!(names.contains(&FIELD_COLUMN_DEF));
        assert!(names.contains(&FIELD_COLUMN_REMARKS));
    }

    #[test]
    fn build_columns_batch_empty_produces_valid_batch() {
        let batch = build_columns_batch(&[]).unwrap();
        assert_eq!(batch.num_rows(), 0);
        assert_eq!(batch.schema().field(0).name(), FIELD_CATALOG_NAME);
    }

    #[test]
    fn build_columns_batch_single_column() {
        let json = r#"{"type":"FIXED","nullable":false,"precision":38,"scale":0}"#;
        let col = decode_data_type_json(json, "ID".to_string(), 1, None, None);
        let metadata = vec![CatalogMetadata {
            catalog_name: "MYDB".to_string(),
            db_schemas: vec![DbSchemaMetadata {
                db_schema_name: "PUBLIC".to_string(),
                tables: vec![TableMetadata {
                    table_name: "MYTABLE".to_string(),
                    table_type: None,
                    columns: vec![col],
                }],
            }],
        }];
        let batch = build_columns_batch(&metadata).unwrap();
        // 1 catalog row
        assert_eq!(batch.num_rows(), 1);

        // Drill down to verify the column struct is present.
        let schemas_list = batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .expect("catalog_db_schemas should be LargeListArray");
        let schemas_struct = schemas_list
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .expect("schemas values should be StructArray");
        let tables_list = schemas_struct
            .column_by_name(FIELD_DB_SCHEMA_TABLES)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .expect("db_schema_tables should be LargeListArray");
        let tables_struct = tables_list
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .expect("table values should be StructArray");
        let cols_list = tables_struct
            .column_by_name(FIELD_TABLE_COLUMNS)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .expect("table_columns should be LargeListArray");
        let cols_struct = cols_list
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .expect("column values should be StructArray");

        assert_eq!(cols_struct.len(), 1, "expected 1 column");

        let col_name_arr = cols_struct
            .column_by_name(FIELD_COLUMN_NAME)
            .unwrap()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(col_name_arr.value(0), "ID");

        let ordinal_arr = cols_struct
            .column_by_name(FIELD_COLUMN_ORDINAL_POSITION)
            .unwrap()
            .as_any()
            .downcast_ref::<Int32Array>()
            .unwrap();
        assert_eq!(ordinal_arr.value(0), 1);

        let logical_type_arr = cols_struct
            .column_by_name(FIELD_COLUMN_LOGICAL_TYPE)
            .unwrap()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(logical_type_arr.value(0), "FIXED");
    }

    #[test]
    fn typed_catalog_tree_preserves_order_and_null_schema_depth() {
        let metadata = vec![
            CatalogMetadata {
                catalog_name: "ZDB".to_string(),
                db_schemas: vec![],
            },
            CatalogMetadata {
                catalog_name: "ADB".to_string(),
                db_schemas: vec![],
            },
        ];

        let batch = build_metadata_batch(&metadata, DEPTH_CATALOGS).unwrap();
        let names = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(names.value(0), "ZDB");
        assert_eq!(names.value(1), "ADB");

        let schemas = batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(schemas.is_null(0));
        assert!(schemas.is_null(1));
    }

    #[test]
    fn typed_schema_tree_preserves_null_table_depth() {
        let metadata = vec![CatalogMetadata {
            catalog_name: "DB".to_string(),
            db_schemas: vec![DbSchemaMetadata {
                db_schema_name: "PUBLIC".to_string(),
                tables: vec![],
            }],
        }];

        let batch = build_metadata_batch(&metadata, DEPTH_DB_SCHEMAS).unwrap();
        let schemas = batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(!schemas.is_null(0));
        let schema_values = schemas
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let tables = schema_values
            .column_by_name(FIELD_DB_SCHEMA_TABLES)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(tables.is_null(0));
    }

    #[test]
    fn typed_table_tree_preserves_types_and_empty_non_null_columns() {
        let metadata = vec![CatalogMetadata {
            catalog_name: "DB".to_string(),
            db_schemas: vec![DbSchemaMetadata {
                db_schema_name: "PUBLIC".to_string(),
                tables: vec![
                    TableMetadata {
                        table_name: "T".to_string(),
                        table_type: Some(TableType::Table),
                        columns: Vec::new(),
                    },
                    TableMetadata {
                        table_name: "V".to_string(),
                        table_type: Some(TableType::View),
                        columns: Vec::new(),
                    },
                ],
            }],
        }];

        let batch = build_metadata_batch(&metadata, DEPTH_TABLES).unwrap();
        let schemas = batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        let schema_values = schemas
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let tables = schema_values
            .column_by_name(FIELD_DB_SCHEMA_TABLES)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        let table_values = tables
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let table_types = table_values
            .column_by_name(FIELD_TABLE_TYPE)
            .unwrap()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(table_types.value(0), "TABLE");
        assert_eq!(table_types.value(1), "VIEW");
        assert_eq!(table_types.null_count(), 0);
        let columns = table_values
            .column_by_name(FIELD_TABLE_COLUMNS)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(!columns.is_null(0));
        assert_eq!(columns.value_length(0), 0);
        assert!(!columns.is_null(1));
        assert_eq!(columns.value_length(1), 0);
    }

    #[test]
    fn typed_column_tree_marks_table_type_unavailable() {
        let column = ColumnDescriptor {
            column_name: "ID".to_string(),
            ordinal_position: 1,
            logical_type: "FIXED".to_string(),
            precision: Some(38),
            scale: Some(0),
            char_length: None,
            byte_length: None,
            nullable: false,
            column_def: None,
            remarks: Some("identifier".to_string()),
        };
        let metadata = vec![CatalogMetadata {
            catalog_name: "DB".to_string(),
            db_schemas: vec![DbSchemaMetadata {
                db_schema_name: "PUBLIC".to_string(),
                tables: vec![TableMetadata {
                    table_name: "T".to_string(),
                    table_type: None,
                    columns: vec![column.clone()],
                }],
            }],
        }];

        let table = &metadata[0].db_schemas[0].tables[0];
        assert_eq!(table.columns, vec![column]);
        assert_eq!(table.table_type, None);
        let batch = build_metadata_batch(&metadata, DEPTH_COLUMNS).unwrap();
        let schemas = batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        let schema_values = schemas
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let tables = schema_values
            .column_by_name(FIELD_DB_SCHEMA_TABLES)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        let table_values = tables
            .values()
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let table_types = table_values
            .column_by_name(FIELD_TABLE_TYPE)
            .unwrap()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(table_types.value(0), "");
        assert!(!table_types.is_null(0));
        let columns = table_values
            .column_by_name(FIELD_TABLE_COLUMNS)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert_eq!(columns.value_length(0), 1);
    }

    // --- Public typed API, with real SHOW response decoding ---

    #[tokio::test]
    async fn typed_catalogs_filters_show_rows() {
        let server = MockServer::start().await;
        mount_show_rows(
            &server,
            "SHOW DATABASES IN ACCOUNT",
            &["name"],
            serde_json::json!([["APP_Z"], ["OTHER_DB"], ["APP_B"]]),
            1,
        )
        .await;
        let (driver, conn_handle) = mock_get_objects_connection(&server).await;
        let mut request = get_objects_request(conn_handle, DEPTH_CATALOGS);
        request.catalog = Some("APP%".into());

        let metadata = driver
            .connection_get_objects_typed(None, request)
            .await
            .unwrap();
        assert_eq!(
            metadata,
            vec![
                CatalogMetadata {
                    catalog_name: "APP_Z".into(),
                    db_schemas: vec![],
                },
                CatalogMetadata {
                    catalog_name: "APP_B".into(),
                    db_schemas: vec![],
                },
            ]
        );
    }

    #[tokio::test]
    async fn typed_schemas_filter_catalog_and_schema_show_rows() {
        let server = MockServer::start().await;
        mount_show_rows(
            &server,
            "SHOW DATABASES IN ACCOUNT",
            &["name"],
            serde_json::json!([["APP_DB"], ["OTHER_DB"]]),
            1,
        )
        .await;
        mount_show_rows(
            &server,
            "SHOW SCHEMAS IN DATABASE \"APP_DB\"",
            &["name", "database_name"],
            serde_json::json!([
                ["PUB_Z", "APP_DB"],
                ["PRIVATE", "APP_DB"],
                ["PUB_OTHER", "OTHER_DB"],
                ["PUB_B", "APP_DB"]
            ]),
            1,
        )
        .await;
        let (driver, conn_handle) = mock_get_objects_connection(&server).await;
        let mut request = get_objects_request(conn_handle, DEPTH_DB_SCHEMAS);
        request.catalog = Some("APP%".into());
        request.db_schema = Some("PUB%".into());

        let metadata = driver
            .connection_get_objects_typed(None, request)
            .await
            .unwrap();
        assert_eq!(
            metadata,
            vec![CatalogMetadata {
                catalog_name: "APP_DB".into(),
                db_schemas: vec![
                    DbSchemaMetadata {
                        db_schema_name: "PUB_Z".into(),
                        tables: vec![],
                    },
                    DbSchemaMetadata {
                        db_schema_name: "PUB_B".into(),
                        tables: vec![],
                    },
                ],
            }]
        );
    }

    #[tokio::test]
    async fn typed_tables_filter_show_rows_and_distinguish_table_from_view() {
        let server = MockServer::start().await;
        mount_show_rows(
            &server,
            "SHOW DATABASES IN ACCOUNT",
            &["name"],
            serde_json::json!([["APP_DB"], ["OTHER_DB"]]),
            3,
        )
        .await;
        mount_show_rows(
            &server,
            "SHOW SCHEMAS IN DATABASE \"APP_DB\"",
            &["name", "database_name"],
            serde_json::json!([["PUBLIC", "APP_DB"], ["PRIVATE", "APP_DB"]]),
            3,
        )
        .await;
        mount_show_rows(
            &server,
            "SHOW OBJECTS LIKE 'T%' IN SCHEMA \"APP_DB\".\"PUBLIC\"",
            &["name", "database_name", "schema_name", "kind"],
            serde_json::json!([
                ["T_TABLE", "APP_DB", "PUBLIC", "TRANSIENT TABLE"],
                ["T_VIEW", "APP_DB", "PUBLIC", "SECURE VIEW"],
                ["T_UNKNOWN", "APP_DB", "PUBLIC", null],
                ["X_SKIP", "APP_DB", "PUBLIC", "VIEW"],
                ["T_SKIP_SCHEMA", "APP_DB", "PRIVATE", "VIEW"],
                ["T_SKIP_CATALOG", "OTHER_DB", "PUBLIC", "VIEW"]
            ]),
            3,
        )
        .await;
        let (driver, conn_handle) = mock_get_objects_connection(&server).await;
        let mut request = get_objects_request(conn_handle, DEPTH_TABLES);
        request.catalog = Some("APP%".into());
        request.db_schema = Some("PUB%".into());
        request.table_name = Some("T%".into());

        let all = driver
            .connection_get_objects_typed(None, request.clone())
            .await
            .unwrap();
        assert_eq!(
            all,
            vec![CatalogMetadata {
                catalog_name: "APP_DB".into(),
                db_schemas: vec![DbSchemaMetadata {
                    db_schema_name: "PUBLIC".into(),
                    tables: vec![
                        TableMetadata {
                            table_name: "T_TABLE".into(),
                            table_type: Some(TableType::Table),
                            columns: vec![],
                        },
                        TableMetadata {
                            table_name: "T_VIEW".into(),
                            table_type: Some(TableType::View),
                            columns: vec![],
                        },
                        TableMetadata {
                            table_name: "T_UNKNOWN".into(),
                            table_type: Some(TableType::Table),
                            columns: vec![],
                        },
                    ],
                }],
            }]
        );

        request.table_type = vec!["vIeW".into()];
        let views = driver
            .connection_get_objects_typed(None, request.clone())
            .await
            .unwrap();
        assert_eq!(
            views[0].db_schemas[0].tables,
            vec![all[0].db_schemas[0].tables[1].clone()]
        );

        request.table_type = vec!["TABLE".into()];
        let tables = driver
            .connection_get_objects_typed(None, request.clone())
            .await
            .unwrap();
        assert_eq!(
            tables[0].db_schemas[0].tables,
            vec![
                all[0].db_schemas[0].tables[0].clone(),
                all[0].db_schemas[0].tables[2].clone()
            ]
        );

        request.table_type = vec!["SYNONYM".into()];
        assert!(
            driver
                .connection_get_objects_typed(None, request)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn typed_columns_filter_and_decode_show_rows_with_legacy_arrow_byte_parity() {
        use crate::apis::database_driver_v1::result_set::InlineData;
        use arrow::ipc::writer::StreamWriter;
        use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

        let server = MockServer::start().await;
        let fixed = r#"{"type":"FIXED","nullable":false,"precision":38,"scale":0}"#;
        let text = r#"{"type":"TEXT","nullable":true,"charLength":25,"byteLength":100}"#;
        mount_show_rows(
            &server,
            "SHOW DATABASES IN ACCOUNT",
            &["name"],
            serde_json::json!([["APP_DB"], ["OTHER_DB"]]),
            2,
        )
        .await;
        mount_show_rows(
            &server,
            "SHOW SCHEMAS IN DATABASE \"APP_DB\"",
            &["name", "database_name"],
            serde_json::json!([["PUBLIC", "APP_DB"], ["PRIVATE", "APP_DB"]]),
            2,
        )
        .await;
        mount_show_rows(
            &server,
            "SHOW COLUMNS LIKE 'I%' IN SCHEMA \"APP_DB\".\"PUBLIC\"",
            &[
                "column_name",
                "table_name",
                "schema_name",
                "database_name",
                "data_type",
                "default",
                "comment",
            ],
            serde_json::json!([
                ["ID", "T_ONE", "PUBLIC", "APP_DB", fixed, "0", "primary key"],
                ["NONMATCH", "T_ONE", "PUBLIC", "APP_DB", fixed, "", ""],
                ["ITEM", "T_ONE", "PUBLIC", "APP_DB", text, "", "item name"],
                ["ID", "X_SKIP", "PUBLIC", "APP_DB", fixed, "", ""],
                ["ID", "T_TWO", "PRIVATE", "APP_DB", fixed, "", ""],
                ["ID", "T_TWO", "PUBLIC", "OTHER_DB", fixed, "", ""]
            ]),
            2,
        )
        .await;
        let (driver, conn_handle) = mock_get_objects_connection(&server).await;
        let mut request = get_objects_request(conn_handle, DEPTH_COLUMNS);
        request.catalog = Some("APP%".into());
        request.db_schema = Some("PUB%".into());
        request.table_name = Some("T%".into());
        request.column_name = Some("I%".into());

        let metadata = driver
            .connection_get_objects_typed(None, request.clone())
            .await
            .unwrap();
        assert_eq!(
            metadata,
            vec![CatalogMetadata {
                catalog_name: "APP_DB".into(),
                db_schemas: vec![DbSchemaMetadata {
                    db_schema_name: "PUBLIC".into(),
                    tables: vec![TableMetadata {
                        table_name: "T_ONE".into(),
                        table_type: None,
                        columns: vec![
                            ColumnDescriptor {
                                column_name: "ID".into(),
                                ordinal_position: 1,
                                logical_type: "FIXED".into(),
                                precision: Some(38),
                                scale: Some(0),
                                char_length: None,
                                byte_length: None,
                                nullable: false,
                                column_def: Some("0".into()),
                                remarks: Some("primary key".into()),
                            },
                            ColumnDescriptor {
                                column_name: "ITEM".into(),
                                ordinal_position: 2,
                                logical_type: "TEXT".into(),
                                precision: None,
                                scale: None,
                                char_length: Some(25),
                                byte_length: Some(100),
                                nullable: true,
                                column_def: None,
                                remarks: Some("item name".into()),
                            },
                        ],
                    }],
                }],
            }]
        );

        // The legacy result-set API must encode the same tree, including the
        // column-depth empty (non-null) Arrow table_type values.
        let expected_batch = build_metadata_batch(&metadata, DEPTH_COLUMNS).unwrap();
        let result = driver.connection_get_objects(None, request).await.unwrap();
        let chunks = driver.result_set_get_chunks(result.handle).await.unwrap();
        let InlineData::ArrowIpc(encoded) = chunks.chunk_data.inline else {
            panic!("GetObjects result set should contain an inline Arrow IPC stream");
        };
        let actual_bytes = BASE64.decode(encoded).unwrap();
        let mut expected_bytes = Vec::new();
        {
            let mut writer =
                StreamWriter::try_new(&mut expected_bytes, &expected_batch.schema()).unwrap();
            writer.write(&expected_batch).unwrap();
            writer.finish().unwrap();
        }
        assert_eq!(actual_bytes, expected_bytes);
        let mut reader = StreamReader::try_new(std::io::Cursor::new(actual_bytes), None).unwrap();
        assert_eq!(reader.schema(), nested_get_objects_schema());
        let actual_batch = reader.next().unwrap().unwrap();
        assert_eq!(actual_batch, expected_batch);
        let schemas = actual_batch
            .column(1)
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(!schemas.is_null(0));
        let schema_values = schemas.values();
        let schema_values = schema_values
            .as_any()
            .downcast_ref::<StructArray>()
            .unwrap();
        let tables = schema_values
            .column_by_name(FIELD_DB_SCHEMA_TABLES)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(!tables.is_null(0));
        let table_values = tables.values();
        let table_values = table_values.as_any().downcast_ref::<StructArray>().unwrap();
        let table_types = table_values
            .column_by_name(FIELD_TABLE_TYPE)
            .unwrap()
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        assert_eq!(table_types.value(0), "");
        assert!(!table_types.is_null(0));
        let columns = table_values
            .column_by_name(FIELD_TABLE_COLUMNS)
            .unwrap()
            .as_any()
            .downcast_ref::<LargeListArray>()
            .unwrap();
        assert!(!columns.is_null(0));
        assert_eq!(columns.value_length(0), 2);
        assert!(reader.next().is_none());
        driver.result_set_release(result.handle).unwrap();
    }

    #[tokio::test]
    async fn typed_api_rejects_invalid_depth() {
        let server = MockServer::start().await;
        let (driver, conn_handle) = mock_get_objects_connection(&server).await;
        let err = driver
            .connection_get_objects_typed(None, get_objects_request(conn_handle, DEPTH_COLUMNS + 1))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("depth 5 is invalid"), "{err}");
    }
}
