//! Stage uploads and downloads that take local paths or a byte stream plus a
//! stage location and PUT/GET options, instead of PUT/GET SQL.
//!
//! With an XP backend registered the transfer runs straight against the backend:
//! stage names and options are interpreted as the 4.x stored-procedure connector
//! did, and no query is submitted. Without one, the arguments are rendered into
//! a single PUT or GET statement that takes the normal GS path, with the stage
//! location and local paths passed through to GS as the caller wrote them.

use std::collections::BTreeMap;
use std::sync::Arc;

use snafu::{OptionExt, ResultExt};
use tokio::sync::Mutex;
use tracing::Instrument;

use super::connection::Connection;
use super::error::*;
use super::global_state::DatabaseDriverV1;
use super::query::{
    download_files_via_xp_backend, list_stage_files_via_xp_backend, remote_file_not_found,
    upload_files_via_xp_backend, upload_stream_via_xp_backend,
};
use super::query_submit::AbortReport;
use super::result_set::{
    ExecuteQueryResult, ResultSetInfo, resolve_reader_ctx, response_to_descriptor,
};
use super::stream_transfer::UploadStreamTarget;
use super::xp_stage_listing::{XpStageBackend, XpStageListing};
use crate::apis::operation_ctx::OperationCtx;
use crate::config::retry::{CleanupWait, RetryPolicy};
use crate::file_manager::{self, ByteSource, MultipartParams, SourceCompressionParam, StageInfo};
use crate::handle_manager::Handle;
use crate::rest::snowflake::query_response::{self, RowsetData};
use crate::xp_backend::stage_listing::NESTED_STAGE_PREFIX;

const FILE_URI_PREFIX: &str = "file://";
const MAX_PARALLEL: i64 = 99;

/// PUT or GET options by name, with values written as in PUT/GET SQL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageTransferOptions(BTreeMap<String, String>);

impl StageTransferOptions {
    pub fn new(options: impl IntoIterator<Item = (String, String)>) -> Self {
        Self(options.into_iter().collect())
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for (i, (name, value)) in self.0.iter().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(name);
            out.push('=');
            out.push_str(value);
        }
        out
    }

    /// Reads the options an XP upload honors. Other names are ignored.
    fn resolve_for_xp_put(&self) -> Result<XpPutOptions, ApiError> {
        let mut resolved = XpPutOptions::default();
        for (name, value) in &self.0 {
            match StageOption::from_name(name) {
                Some(StageOption::AutoCompress) => {
                    resolved.auto_compress = parse_bool(name, value)?
                }
                Some(StageOption::Overwrite) => resolved.overwrite = parse_bool(name, value)?,
                Some(StageOption::SourceCompression) => {
                    resolved.source_compression = SourceCompressionParam::from_name(value)
                        .with_context(|| InvalidArgumentSnafu {
                            argument: format!("Unknown SOURCE_COMPRESSION value: {value}"),
                        })?;
                }
                Some(StageOption::Parallel) => validate_parallel(value)?,
                _ => {}
            }
        }
        Ok(resolved)
    }

    /// Checks the options an XP download honors and returns its `PATTERN` as a
    /// SQL string literal. Other names are ignored.
    fn resolve_for_xp_get(&self) -> Result<Option<String>, ApiError> {
        let mut pattern = None;
        for (name, value) in &self.0 {
            match StageOption::from_name(name) {
                Some(StageOption::Parallel) => validate_parallel(value)?,
                Some(StageOption::Pattern) if !value.trim().is_empty() => {
                    pattern = Some(sql_string_literal(value.trim())?);
                }
                _ => {}
            }
        }
        Ok(pattern)
    }
}

/// Stage transfer option names the driver interprets; other names are ignored.
#[derive(Clone, Copy)]
enum StageOption {
    AutoCompress,
    Overwrite,
    SourceCompression,
    Parallel,
    Pattern,
}

impl StageOption {
    /// Resolves an option name case-insensitively, without allocating.
    fn from_name(name: &str) -> Option<Self> {
        const NAMES: &[(&str, StageOption)] = &[
            ("AUTO_COMPRESS", StageOption::AutoCompress),
            ("OVERWRITE", StageOption::Overwrite),
            ("SOURCE_COMPRESSION", StageOption::SourceCompression),
            ("PARALLEL", StageOption::Parallel),
            ("PATTERN", StageOption::Pattern),
        ];
        crate::utils::find_ignore_ascii_case(NAMES, name)
    }
}

fn validate_parallel(value: &str) -> Result<(), ApiError> {
    match value.trim().parse::<i64>() {
        Ok(parallel) if (1..=MAX_PARALLEL).contains(&parallel) => Ok(()),
        _ => InvalidArgumentSnafu {
            argument: format!("PARALLEL must be between 1 and {MAX_PARALLEL}: {value}"),
        }
        .fail(),
    }
}

fn parse_bool(name: &str, value: &str) -> Result<bool, ApiError> {
    const BOOLS: &[(&str, bool)] = &[("TRUE", true), ("FALSE", false)];
    match crate::utils::find_ignore_ascii_case(BOOLS, value.trim()) {
        Some(parsed) => Ok(parsed),
        None => InvalidArgumentSnafu {
            argument: format!("{name} must be TRUE or FALSE: {value}"),
        }
        .fail(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct XpPutOptions {
    auto_compress: bool,
    overwrite: bool,
    source_compression: SourceCompressionParam,
}

impl Default for XpPutOptions {
    fn default() -> Self {
        Self {
            auto_compress: true,
            overwrite: false,
            source_compression: SourceCompressionParam::AutoDetect,
        }
    }
}

/// An XP chunked stage upload, resolved when the session opens and run at
/// `finish`.
#[derive(Clone)]
pub(super) struct XpStreamUpload {
    xp: XpStageBackend,
    destination: StreamDestination,
    options: XpPutOptions,
}

/// How a stage location is spelled into the upload's destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StageNaming {
    /// As the 4.x stored-procedure connector read it: `'`-unquoted with `\'`
    /// unescaped, and `@`-prefixed unless it starts with `@` or `snow://`.
    Xp,
    /// As the stage operand of the PUT sent to GS: one pair of `'` stripped,
    /// and `@`-prefixed unless it starts with `@`, `snow://` or `/`.
    Gs,
}

/// A stage directory and the file name written into it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StreamDestination {
    stage_dir: String,
    filename: String,
}

/// Parses the destination of a chunked upload, which names a file. Both
/// naming rules then split at the last `/` and require a non-empty directory
/// and file name.
fn parse_stream_destination(
    stage_location: &str,
    naming: StageNaming,
) -> Result<StreamDestination, ApiError> {
    let stage = match naming {
        StageNaming::Xp => normalize_stage_location(stage_location),
        StageNaming::Gs => gs_stage_ref(stage_location),
    };
    match stage.rsplit_once('/') {
        Some((dir, file)) if !dir.is_empty() && !file.is_empty() => Ok(StreamDestination {
            stage_dir: dir.to_string(),
            filename: file.to_string(),
        }),
        _ => InvalidArgumentSnafu {
            argument: format!(
                "Upload stream destination must name a stage directory and a file: \
                 {stage_location}"
            ),
        }
        .fail(),
    }
}

/// `raw` as a SQL string literal: a single- or dollar-quoted value as written,
/// so the server reads its escapes as it would in the SQL; a bare value quoted
/// with `\` and `'` escaped, so the server reads it unchanged.
///
/// The literal is spliced into an `ls` statement, so a quoted value must be
/// exactly one literal: one that closes early and continues the statement is
/// rejected.
fn sql_string_literal(raw: &str) -> Result<String, ApiError> {
    let dollar_quoted = raw.len() >= 4 && raw.starts_with("$$") && raw.ends_with("$$");
    let well_formed = if dollar_quoted {
        raw[2..].find("$$") == Some(raw.len() - 4)
    } else if is_single_quoted(raw) {
        is_one_single_quoted_literal(raw)
    } else {
        return Ok(format!(
            "'{}'",
            raw.replace('\\', "\\\\").replace('\'', "''")
        ));
    };
    if !well_formed {
        return InvalidArgumentSnafu {
            argument: "PATTERN must be a single string literal".to_string(),
        }
        .fail();
    }
    Ok(raw.to_string())
}

/// Whether `raw` is one `'...'` literal, reading `\x` and `''` as escapes.
fn is_one_single_quoted_literal(raw: &str) -> bool {
    let Some(inner) = raw.strip_prefix('\'') else {
        return false;
    };
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if chars.next().is_none() {
                    return false;
                }
            }
            '\'' => {
                let rest = chars.as_str();
                if rest.is_empty() {
                    return true;
                }
                if !rest.starts_with('\'') {
                    return false;
                }
                chars.next();
            }
            _ => {}
        }
    }
    false
}

fn is_single_quoted(name: &str) -> bool {
    name.len() >= 2 && name.starts_with('\'') && name.ends_with('\'')
}

/// Strips one level of single quotes, reading `''`, `\'` and `\\` as the
/// escapes of a SQL string literal. Any other backslash, as in `\n`, is kept
/// with the character after it, as the 4.x stored-procedure connector kept it,
/// so the path is the one written and not a different file. A bare value is
/// returned as written. This is the only unquoting an operand or option value
/// gets, so a value unquoted twice cannot lose or gain characters.
fn unquote(name: &str) -> String {
    let name = name.trim();
    if !is_single_quoted(name) {
        return name.to_string();
    }
    let mut chars = name[1..name.len() - 1].chars().peekable();
    let mut unquoted = String::with_capacity(name.len());
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next_if(|&next| next == '\'' || next == '\\') {
                Some(escaped) => unquoted.push(escaped),
                None => unquoted.push('\\'),
            },
            '\'' => {
                chars.next_if_eq(&'\'');
                unquoted.push('\'');
            }
            _ => unquoted.push(c),
        }
    }
    unquoted
}

/// Unquotes a stage location and adds the `@` prefix unless it is already a
/// stage name or a `snow://` URL.
fn normalize_stage_location(name: &str) -> String {
    let unquoted = unquote(name);
    if unquoted.starts_with('@') || unquoted.starts_with(NESTED_STAGE_PREFIX) {
        unquoted
    } else {
        format!("@{unquoted}")
    }
}

/// The stage file an XP download stream reads: `source_filename` inside the
/// stage location `stage_name`, named as an XP GET names it.
pub(super) fn xp_download_stream_source(stage_name: &str, source_filename: &str) -> String {
    let stage = normalize_stage_location(stage_name);
    format!("{}/{source_filename}", stage.trim_end_matches('/'))
}

fn local_path(name: &str) -> String {
    let unquoted = unquote(name);
    unquoted
        .strip_prefix(FILE_URI_PREFIX)
        .map(str::to_string)
        .unwrap_or(unquoted)
}

fn gs_stage_ref(stage_location: &str) -> String {
    let stage = stage_location.trim();
    let stage = if is_single_quoted(stage) {
        &stage[1..stage.len() - 1]
    } else {
        stage
    };
    if stage.starts_with('@') || stage.starts_with(NESTED_STAGE_PREFIX) || stage.starts_with('/') {
        stage.to_string()
    } else {
        format!("@{stage}")
    }
}

// PUT and GET take no bind parameters for their file and stage operands, so
// they and the options are written into the statement. The local path and stage
// location go in as the caller wrote them, quoting included, and option names
// and values are not checked: GS parses the statement.
fn sql_local_operand(local_path: &str) -> String {
    let local = local_path.trim();
    if local.starts_with('\'') || local.starts_with(FILE_URI_PREFIX) {
        local.to_string()
    } else {
        format!("{FILE_URI_PREFIX}{local}")
    }
}

fn sql_stage_operand(stage_location: &str) -> String {
    let stage = stage_location.trim();
    if stage.starts_with('\'')
        || stage.starts_with('@')
        || stage.starts_with(NESTED_STAGE_PREFIX)
        || stage.starts_with('/')
    {
        stage.to_string()
    } else {
        format!("@{stage}")
    }
}

fn render_put_sql(
    local_file_name: &str,
    stage_location: &str,
    options: &StageTransferOptions,
) -> String {
    format!(
        "PUT {} {} {}",
        sql_local_operand(local_file_name),
        sql_stage_operand(stage_location),
        options.render()
    )
    .trim_end()
    .to_string()
}

fn render_get_sql(
    stage_location: &str,
    target_directory: &str,
    options: &StageTransferOptions,
) -> String {
    format!(
        "GET {} {} {}",
        sql_stage_operand(stage_location),
        sql_local_operand(target_directory),
        options.render()
    )
    .trim_end()
    .to_string()
}

fn render_stream_put_sql(
    destination: &StreamDestination,
    options: &StageTransferOptions,
) -> String {
    format!(
        "PUT {FILE_URI_PREFIX}{} {} {}",
        destination.filename,
        destination.stage_dir,
        options.render()
    )
    .trim_end()
    .to_string()
}

/// A PUT or GET statement split into the arguments of
/// [`DatabaseDriverV1::connection_stage_upload`] or
/// [`DatabaseDriverV1::connection_stage_download`]. The operands are kept as
/// written, quoting included, because those arguments are read the same way
/// when a caller passes them directly. Option values are unquoted.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SqlStageTransfer {
    Upload {
        local_file_name: String,
        stage_location: String,
        options: StageTransferOptions,
    },
    Download {
        stage_location: String,
        target_directory: String,
        options: StageTransferOptions,
    },
}

/// Parses `PUT <file://...> <stage> [OPTION=value ...]` or
/// `GET <stage> <file://...> [OPTION=value ...]`. Operands may be bare or
/// single-quoted, and a bare stage may hold a double-quoted identifier with
/// spaces. Comments may sit between tokens. Option values are unquoted except
/// `PATTERN`, which stays the SQL literal the user wrote. A statement of any
/// other shape is not supported, and the error does not repeat the SQL, which
/// can hold local paths.
fn parse_put_get_sql(sql: &str) -> Result<SqlStageTransfer, ApiError> {
    let unsupported = || {
        NotImplementedSnafu {
            feature: "PUT/GET of this form in stored procedures",
        }
        .build()
    };
    let statement = super::statement::skip_leading_whitespace_and_comments(sql)
        .trim_end()
        .trim_end_matches(';');
    let (command, rest) = statement.split_at_checked(3).ok_or_else(unsupported)?;
    let tokens = tokenize_put_get(rest).ok_or_else(unsupported)?;
    let [first, second, option_tokens @ ..] = tokens.as_slice() else {
        return Err(unsupported());
    };
    let options =
        StageTransferOptions::new(parse_put_get_options(option_tokens).ok_or_else(unsupported)?);
    let is_local = |operand: &str| unquote(operand).starts_with(FILE_URI_PREFIX);
    if command.eq_ignore_ascii_case("PUT") && is_local(first) && !is_local(second) {
        Ok(SqlStageTransfer::Upload {
            local_file_name: first.clone(),
            stage_location: second.clone(),
            options,
        })
    } else if command.eq_ignore_ascii_case("GET") && !is_local(first) && is_local(second) {
        Ok(SqlStageTransfer::Download {
            stage_location: first.clone(),
            target_directory: second.clone(),
            options,
        })
    } else {
        Err(unsupported())
    }
}

/// Splits the operands and options of a PUT or GET at whitespace. A quoted run
/// does not end a token: a single-quoted run reads `''` and `\x` as escapes, a
/// double-quoted identifier reads `""`, and a `$$`-quoted run ends at `$$`. A
/// `--` or `/* */` comment that starts a token is skipped, so one can sit
/// right after the keyword, as in `PUT/* c */file:///tmp/a @st`. A `;` outside
/// quotes ends the statement, so it cannot appear in a token. Returns `None` on
/// an unterminated quote or comment, or on that `;`.
// TODO(SNOW-4689459): build these tokens from a scanner shared with
// `crate::sql_script`, so quote and comment rules live in one place.
fn tokenize_put_get(s: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = s.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        if starts_with_at(&chars, i, "--") {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if starts_with_at(&chars, i, "/*") {
            i = (i + 2..chars.len()).find(|&j| starts_with_at(&chars, j, "*/"))? + 2;
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i = match chars[i] {
                '\'' => skip_quoted(&chars, i, '\'', true)?,
                '"' => skip_quoted(&chars, i, '"', false)?,
                '$' if chars.get(i + 1) == Some(&'$') => skip_dollar_quoted(&chars, i)?,
                ';' => return None,
                _ => i + 1,
            };
        }
        tokens.push(chars[start..i].iter().collect());
    }
    Some(tokens)
}

fn starts_with_at(chars: &[char], i: usize, pattern: &str) -> bool {
    pattern
        .chars()
        .enumerate()
        .all(|(k, c)| chars.get(i + k) == Some(&c))
}

/// The index just past the quote that closes the run opened at `start`. A
/// doubled quote is an escaped quote, and with `backslash_escapes` a backslash
/// escapes the next character.
fn skip_quoted(
    chars: &[char],
    start: usize,
    quote: char,
    backslash_escapes: bool,
) -> Option<usize> {
    let mut i = start + 1;
    loop {
        match chars.get(i)? {
            '\\' if backslash_escapes => i += 2,
            c if *c == quote && chars.get(i + 1) == Some(&quote) => i += 2,
            c if *c == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
}

/// The index just past the `$$` that closes the run opened at `start`.
fn skip_dollar_quoted(chars: &[char], start: usize) -> Option<usize> {
    (start + 2..chars.len())
        .find(|&i| starts_with_at(chars, i, "$$"))
        .map(|i| i + 2)
}

/// Pairs `KEY=VALUE`, `KEY= VALUE`, `KEY =VALUE` and `KEY = VALUE` tokens.
/// Returns `None` for a token that is not part of such a pair.
fn parse_put_get_options(tokens: &[String]) -> Option<Vec<(String, String)>> {
    let mut tokens = tokens.iter();
    let mut pairs = Vec::new();
    while let Some(token) = tokens.next() {
        // A pair is one token, or it is split at the spaces around its `=`.
        let mut pair = token.clone();
        if !pair.contains('=') {
            let equals = tokens.next()?;
            if !equals.starts_with('=') {
                return None;
            }
            pair.push_str(equals);
        }
        // Only an empty value continues into the next token, so `PATTERN=.*=`
        // is complete and `PARALLEL=4` after it is the next option.
        if pair
            .split_once('=')
            .is_some_and(|(_, value)| value.is_empty())
        {
            pair.push_str(tokens.next()?);
        }
        pairs.push(pair);
    }
    pairs
        .into_iter()
        .map(|pair| {
            let (name, value) = pair.split_once('=')?;
            if name.is_empty() || value.is_empty() {
                return None;
            }
            let value = if name.eq_ignore_ascii_case("PATTERN") {
                value.to_string()
            } else {
                unquote(value)
            };
            Some((name.to_string(), value))
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
enum TransferDirection {
    Upload,
    Download,
}

impl TransferDirection {
    /// The `command` a GS PUT or GET response carries, which shapes the
    /// result set's columns.
    fn gs_command(self) -> &'static str {
        match self {
            Self::Upload => "UPLOAD",
            Self::Download => "DOWNLOAD",
        }
    }
}

/// Settings every XP transfer reads from the connection.
struct XpTransferSettings {
    retry_policy: RetryPolicy,
    put_compress_level: u32,
    put_tempdir: Option<std::path::PathBuf>,
    unsafe_file_write: bool,
    transport: file_manager::StageTransport,
    cleanup_wait: CleanupWait,
}

impl DatabaseDriverV1 {
    async fn xp_transfer_settings(&self, conn: &Arc<Mutex<Connection>>) -> XpTransferSettings {
        let conn = conn.lock().await;
        let transfer = self.governor.register_command(1);
        let settings = conn.effective_settings();
        XpTransferSettings {
            retry_policy: RetryPolicy::put_get(&settings),
            cleanup_wait: conn.timeout_config.cleanup_wait,
            put_compress_level: conn
                .put_compress_level(self.wrapper_presets.put_compress_level_default),
            put_tempdir: conn.put_tempdir(),
            unsafe_file_write: conn.unsafe_file_write(),
            transport: conn.stage_transport(&self.crl_manager, &self.root_store_provider, transfer),
        }
    }

    async fn xp_backend_for(
        &self,
        conn: &Arc<Mutex<Connection>>,
    ) -> Result<Option<XpStageBackend>, ApiError> {
        let backend = conn.lock().await.xp_backend_arc().context(QuerySnafu)?;
        Ok(backend.map(|backend| XpStageBackend::new(backend, conn.clone())))
    }

    async fn xp_transfer_result(
        &self,
        conn: &Arc<Mutex<Connection>>,
        direction: TransferDirection,
        rowset_data: RowsetData,
    ) -> Result<ResultSetInfo, ApiError> {
        let descriptor = response_to_descriptor(
            &query_response::Data::command_only(direction.gs_command()),
            &self.wrapper_presets,
        );
        let reader_ctx = resolve_reader_ctx(conn).await?;
        let handle = self.create_result_set(descriptor.clone(), rowset_data, reader_ctx);
        Ok(ResultSetInfo { handle, descriptor })
    }

    /// Uploads the local file or glob `local_file_name` to `stage_location`.
    pub async fn connection_stage_upload(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        local_file_name: String,
        stage_location: String,
        options: StageTransferOptions,
    ) -> Result<ResultSetInfo, ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        async {
            let conn = self
                .connections
                .get_obj(conn_handle)
                .context(InvalidArgumentSnafu {
                    argument: "Connection handle not found",
                })?;
            let Some(xp) = self.xp_backend_for(&conn).await? else {
                let sql = render_put_sql(&local_file_name, &stage_location, &options);
                return self
                    .stage_transfer_via_statement(operation_ctx, conn_handle, sql)
                    .await;
            };

            let _session_guard = self.lock_session_if_needed(&conn).await;
            self.xp_stage_upload(
                operation_ctx,
                &conn,
                &xp.listing(None),
                &local_file_name,
                &stage_location,
                &options,
            )
            .await
        }
        .instrument(crate::snowflake_op_span!(
            "connection_stage_upload",
            telemetry_id
        ))
        .await
    }

    /// The XP half of [`Self::connection_stage_upload`]. The caller holds the
    /// session lock if the connection serializes session operations.
    async fn xp_stage_upload(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn: &Arc<Mutex<Connection>>,
        xp: &XpStageListing<'_>,
        local_file_name: &str,
        stage_location: &str,
        options: &StageTransferOptions,
    ) -> Result<ResultSetInfo, ApiError> {
        let xp_options = options.resolve_for_xp_put()?;
        let settings = self.xp_transfer_settings(conn).await;
        let upload_data = file_manager::UploadData {
            src_location_pattern: local_path(local_file_name),
            stage_info: StageInfo::for_xp_backend(
                &normalize_stage_location(stage_location),
                &settings.transport,
            ),
            encryption_material: None,
            auto_compress: xp_options.auto_compress,
            source_compression: xp_options.source_compression,
            overwrite: xp_options.overwrite,
            flavor: self.wrapper_presets.put_get_resultset_flavor.clone(),
            legacy_odbc_compression_autodetect: self
                .wrapper_presets
                .legacy_odbc_compression_autodetect,
            skip_upload_on_content_match: false,
            multipart: MultipartParams::from_server(None, Some(1)),
            put_fastfail: true,
            put_compress_level: settings.put_compress_level,
            put_tempdir: settings.put_tempdir,
            cwd: None,
            transfer: settings.transport.transfer.clone(),
        };
        let rowset_data = upload_files_via_xp_backend(
            &upload_data,
            &settings.retry_policy,
            xp,
            operation_ctx
                .map(|operation_ctx| operation_ctx.bind_cleanup_scope(settings.cleanup_wait)),
        )
        .await
        .context(QueryResponseProcessSnafu)?;
        self.xp_transfer_result(conn, TransferDirection::Upload, rowset_data)
            .await
    }

    /// Downloads the stage file, or every file under the stage prefix,
    /// `stage_location` names into the local directory `target_directory`.
    ///
    /// With an XP backend the files are the ones `list_stage_files` reports for
    /// the prefix, downloaded one at a time. No match follows the same rule as
    /// a GET through GS: an empty result for wrappers with
    /// `legacy_empty_get_on_missing`, otherwise a remote-file-not-found error.
    pub async fn connection_stage_download(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        stage_location: String,
        target_directory: String,
        options: StageTransferOptions,
    ) -> Result<ResultSetInfo, ApiError> {
        let telemetry_id = self.telemetry_id_for_conn(conn_handle).await;
        async {
            let conn = self
                .connections
                .get_obj(conn_handle)
                .context(InvalidArgumentSnafu {
                    argument: "Connection handle not found",
                })?;
            let Some(xp) = self.xp_backend_for(&conn).await? else {
                let sql = render_get_sql(&stage_location, &target_directory, &options);
                return self
                    .stage_transfer_via_statement(operation_ctx, conn_handle, sql)
                    .await;
            };

            let _session_guard = self.lock_session_if_needed(&conn).await;
            self.xp_stage_download(
                operation_ctx,
                &conn,
                &xp.listing(None),
                &stage_location,
                &target_directory,
                &options,
            )
            .await
        }
        .instrument(crate::snowflake_op_span!(
            "connection_stage_download",
            telemetry_id
        ))
        .await
    }

    /// The XP half of [`Self::connection_stage_download`]. The caller holds
    /// the session lock if the connection serializes session operations.
    async fn xp_stage_download(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn: &Arc<Mutex<Connection>>,
        xp: &XpStageListing<'_>,
        stage_location: &str,
        target_directory: &str,
        options: &StageTransferOptions,
    ) -> Result<ResultSetInfo, ApiError> {
        let pattern = options.resolve_for_xp_get()?;
        let stage = normalize_stage_location(stage_location);
        let src_locations = list_stage_files_via_xp_backend(&stage, pattern.as_deref(), xp)
            .await
            .context(QueryResponseProcessSnafu)?;
        if src_locations.is_empty() {
            if !self.wrapper_presets.legacy_empty_get_on_missing {
                return Err(remote_file_not_found()).context(QueryResponseProcessSnafu);
            }
            return self
                .xp_transfer_result(
                    conn,
                    TransferDirection::Download,
                    RowsetData::Download(Vec::new()),
                )
                .await;
        }

        let settings = self.xp_transfer_settings(conn).await;
        let file_count = src_locations.len();
        let download_data = file_manager::DownloadData {
            src_locations,
            local_location: local_path(target_directory),
            stage_info: StageInfo::for_xp_backend(&stage, &settings.transport),
            encryption_materials: vec![None; file_count],
            presigned_urls: vec![None; file_count],
            flavor: self.wrapper_presets.put_get_resultset_flavor.clone(),
            multipart: MultipartParams::from_server(None, Some(1)),
            unsafe_file_write: settings.unsafe_file_write,
            get_fastfail: true,
            cwd: None,
            transfer: settings.transport.transfer.clone(),
        };
        let rowset_data = download_files_via_xp_backend(
            download_data,
            &settings.retry_policy,
            xp,
            operation_ctx
                .map(|operation_ctx| operation_ctx.bind_cleanup_scope(settings.cleanup_wait)),
        )
        .await
        .context(QueryResponseProcessSnafu)?;
        self.xp_transfer_result(conn, TransferDirection::Download, rowset_data)
            .await
    }

    /// Runs PUT or GET SQL against the XP backend, if one is registered, the
    /// way [`Self::connection_stage_upload`] and
    /// [`Self::connection_stage_download`] run their arguments: GS cannot run a
    /// file transfer for a stored procedure, so the SQL is never submitted.
    /// Returns `None` without an XP backend, and the SQL takes the GS path.
    /// The caller holds the session lock if the connection serializes session
    /// operations. Any stage listing runs as a request of `report`'s operation.
    ///
    /// Only stored procedures register an XP backend, and this path does not
    /// apply the statement's `CWD`, `PUT_FASTFAIL`, `GET_FASTFAIL`,
    /// `SKIP_UPLOAD_ON_CONTENT_MATCH` or timeout settings: the transfer uses
    /// the fixed values its XP helpers set (fastfail on, content-match skip
    /// off, no timeout), and a relative `file://` path is not resolved against
    /// a working directory.
    pub(super) async fn try_xp_sql_stage_transfer(
        &self,
        operation_ctx: Option<&OperationCtx>,
        report: &AbortReport,
        conn: &Arc<Mutex<Connection>>,
        sql: &str,
    ) -> Result<Option<ResultSetInfo>, ApiError> {
        let Some(xp) = self.xp_backend_for(conn).await? else {
            return Ok(None);
        };
        let info = match parse_put_get_sql(sql)? {
            SqlStageTransfer::Upload {
                local_file_name,
                stage_location,
                options,
            } => {
                self.xp_stage_upload(
                    operation_ctx,
                    conn,
                    &xp.listing(Some(report)),
                    &local_file_name,
                    &stage_location,
                    &options,
                )
                .await?
            }
            SqlStageTransfer::Download {
                stage_location,
                target_directory,
                options,
            } => {
                self.xp_stage_download(
                    operation_ctx,
                    conn,
                    &xp.listing(Some(report)),
                    &stage_location,
                    &target_directory,
                    &options,
                )
                .await?
            }
        };
        Ok(Some(info))
    }

    /// Resolves the destination of a chunked stage upload when its session
    /// opens. Without an XP backend the upload becomes the PUT sent to GS at
    /// `finish`.
    pub(super) async fn stage_upload_stream_target(
        &self,
        conn: &Arc<Mutex<Connection>>,
        stage_location: &str,
        options: StageTransferOptions,
    ) -> Result<UploadStreamTarget, ApiError> {
        let Some(xp) = self.xp_backend_for(conn).await? else {
            let destination = parse_stream_destination(stage_location, StageNaming::Gs)?;
            return Ok(UploadStreamTarget::Sql {
                sql: render_stream_put_sql(&destination, &options),
                query_tag: None,
            });
        };
        Ok(UploadStreamTarget::Xp(XpStreamUpload {
            xp,
            destination: parse_stream_destination(stage_location, StageNaming::Xp)?,
            options: options.resolve_for_xp_put()?,
        }))
    }

    /// Runs an XP chunked stage upload whose bytes are in `source`. Any stage
    /// listing runs as a request of `report`'s operation, and a serialized
    /// session stays locked until that operation is settled.
    pub(super) async fn run_xp_stream_upload(
        &self,
        report: &AbortReport,
        conn_handle: Handle,
        upload: XpStreamUpload,
        source: ByteSource,
    ) -> Result<ResultSetInfo, ApiError> {
        let conn = self
            .connections
            .get_obj(conn_handle)
            .context(InvalidArgumentSnafu {
                argument: "Connection handle not found",
            })?;
        self.lock_session_until_settled(report, &conn).await;
        let settings = self.xp_transfer_settings(&conn).await;
        let single = file_manager::SingleUploadData {
            source: ByteSource::Bytes(bytes::Bytes::new()),
            filename: upload.destination.filename,
            stage_info: StageInfo::for_xp_backend(
                &upload.destination.stage_dir,
                &settings.transport,
            ),
            encryption_material: None,
            auto_compress: upload.options.auto_compress,
            source_compression: upload.options.source_compression,
            overwrite: upload.options.overwrite,
            flavor: self.wrapper_presets.put_get_resultset_flavor.clone(),
            legacy_odbc_compression_autodetect: self
                .wrapper_presets
                .legacy_odbc_compression_autodetect,
            skip_upload_on_content_match: false,
            multipart: MultipartParams::from_server(None, Some(1)),
            put_compress_level: settings.put_compress_level,
            put_tempdir: settings.put_tempdir,
            transfer: settings.transport.transfer.clone(),
        };
        let rowset_data = upload_stream_via_xp_backend(
            source,
            single,
            &settings.retry_policy,
            &upload.xp.listing(Some(report)),
        )
        .await
        .context(QueryResponseProcessSnafu)?;
        self.xp_transfer_result(&conn, TransferDirection::Upload, rowset_data)
            .await
    }

    /// Runs `sql` through a short-lived statement and returns its result set.
    async fn stage_transfer_via_statement(
        &self,
        operation_ctx: Option<&OperationCtx>,
        conn_handle: Handle,
        sql: String,
    ) -> Result<ResultSetInfo, ApiError> {
        let stmt = self.statement_new(conn_handle)?;
        let result = async {
            self.statement_set_sql_query(stmt, sql).await?;
            self.statement_execute_query(operation_ctx, stmt, None, None, None, None)
                .await
        }
        .await;
        let _ = self.statement_release(stmt);
        match result? {
            ExecuteQueryResult::Single { info, .. } => Ok(info),
            ExecuteQueryResult::Multi { .. } => InvalidArgumentSnafu {
                argument: "A stage transfer returned multiple result sets",
            }
            .fail(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::apis::database_driver_v1::ErrorKind;
    use crate::apis::database_driver_v1::global_state::WrapperPresets;
    use crate::apis::database_driver_v1::xp_stage_test_support::{StageBackend, xp_stage_driver};

    fn options(pairs: &[(&str, &str)]) -> StageTransferOptions {
        StageTransferOptions::new(pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())))
    }

    #[test]
    fn unquote_strips_quotes_and_unescapes_single_quotes() {
        assert_eq!(unquote("'@st/it\\'s'"), "@st/it's");
        assert_eq!(unquote("  @st  "), "@st");
        assert_eq!(unquote("'"), "'");
    }

    #[test]
    fn unquote_keeps_other_backslash_escapes_as_written() {
        assert_eq!(unquote(r"'a\nb'"), r"a\nb");
        assert_eq!(unquote(r"'a\t\x41\101'"), r"a\t\x41\101");
        assert_eq!(unquote(r"'a\\nb'"), r"a\nb");
        assert_eq!(unquote(r"'a\'"), r"a\");
    }

    #[test]
    fn stage_location_gets_an_at_prefix_unless_it_has_one() {
        assert_eq!(normalize_stage_location("mystage/dir"), "@mystage/dir");
        assert_eq!(normalize_stage_location("'@mystage/dir'"), "@mystage/dir");
        assert_eq!(normalize_stage_location("snow://x/y"), "snow://x/y");
        assert_eq!(
            normalize_stage_location("@\"my stage\"/dir"),
            "@\"my stage\"/dir"
        );
    }

    #[test]
    fn xp_download_stream_source_names_the_stage_as_an_xp_get_does() {
        for stage_name in ["'@st/dir'", "st/dir", "@st/dir/", "  '@st/dir/'  "] {
            assert_eq!(
                xp_download_stream_source(stage_name, "f.csv"),
                "@st/dir/f.csv",
                "{stage_name:?}"
            );
        }
        assert_eq!(
            xp_download_stream_source("'@st/it\\'s'", "f.csv"),
            "@st/it's/f.csv"
        );
        assert_eq!(
            xp_download_stream_source("snow://x/y", "f.csv"),
            "snow://x/y/f.csv"
        );
    }

    #[test]
    fn local_path_drops_quotes_and_file_scheme() {
        assert_eq!(local_path("'file:///tmp/my file.csv'"), "/tmp/my file.csv");
        assert_eq!(local_path("file:///tmp/it\\'s.csv"), "/tmp/it\\'s.csv");
        assert_eq!(local_path("'file:///tmp/it\\'s.csv'"), "/tmp/it's.csv");
        assert_eq!(local_path("/tmp/x.csv"), "/tmp/x.csv");
    }

    fn destination(stage_dir: &str, filename: &str) -> StreamDestination {
        StreamDestination {
            stage_dir: stage_dir.to_string(),
            filename: filename.to_string(),
        }
    }

    #[test]
    fn stream_destination_splits_at_the_last_slash_in_both_namings() {
        for naming in [StageNaming::Xp, StageNaming::Gs] {
            assert_eq!(
                parse_stream_destination("'st/dir/name.csv'", naming).unwrap(),
                destination("@st/dir", "name.csv"),
                "{naming:?}"
            );
            for invalid in ["@st/dir/", "name.csv", "@name.csv"] {
                assert!(
                    parse_stream_destination(invalid, naming).is_err(),
                    "{naming:?} must reject {invalid:?}"
                );
            }
        }
    }

    #[test]
    fn stream_destination_naming_differs_only_where_the_two_rules_do() {
        assert_eq!(
            parse_stream_destination("/dir/name.csv", StageNaming::Gs).unwrap(),
            destination("/dir", "name.csv")
        );
        assert_eq!(
            parse_stream_destination("/dir/name.csv", StageNaming::Xp).unwrap(),
            destination("@/dir", "name.csv")
        );
        assert!(parse_stream_destination("/name.csv", StageNaming::Gs).is_err());
        assert_eq!(
            parse_stream_destination("/name.csv", StageNaming::Xp).unwrap(),
            destination("@", "name.csv")
        );
        assert_eq!(
            parse_stream_destination("'@st/it\\'s.csv'", StageNaming::Xp).unwrap(),
            destination("@st", "it's.csv")
        );
        assert_eq!(
            parse_stream_destination("'@st/it\\'s.csv'", StageNaming::Gs).unwrap(),
            destination("@st", "it\\'s.csv")
        );
    }

    #[test]
    fn xp_options_default_to_put_defaults() {
        assert_eq!(
            options(&[]).resolve_for_xp_put().unwrap(),
            XpPutOptions::default()
        );
    }

    #[test]
    fn xp_options_are_case_insensitive_and_ignore_unknown_names() {
        let resolved = options(&[
            ("auto_compress", "False"),
            ("OVERWRITE", "true"),
            ("source_compression", "gzip"),
            ("NOT_A_PUT_OPTION", "whatever"),
        ])
        .resolve_for_xp_put()
        .unwrap();
        assert_eq!(
            resolved,
            XpPutOptions {
                auto_compress: false,
                overwrite: true,
                source_compression: SourceCompressionParam::Gzip,
            }
        );
    }

    #[test]
    fn xp_options_reject_malformed_values() {
        for (name, value) in [
            ("OVERWRITE", "maybe"),
            ("AUTO_COMPRESS", "1"),
            ("SOURCE_COMPRESSION", "zip"),
            ("PARALLEL", "0"),
            ("PARALLEL", "100"),
            ("PARALLEL", "four"),
        ] {
            assert!(
                options(&[(name, value)]).resolve_for_xp_put().is_err(),
                "{name}={value} must be rejected"
            );
        }
        assert!(options(&[("PARALLEL", "99")]).resolve_for_xp_put().is_ok());
    }

    #[test]
    fn put_sql_passes_caller_quoting_through() {
        let sql = render_put_sql(
            "'file:///tmp/it\\'s.csv'",
            "mystage/dir",
            &options(&[("OVERWRITE", "TRUE"), ("AUTO_COMPRESS", "FALSE")]),
        );
        assert_eq!(
            sql,
            "PUT 'file:///tmp/it\\'s.csv' @mystage/dir AUTO_COMPRESS=FALSE OVERWRITE=TRUE"
        );
        assert_eq!(
            render_put_sql("/tmp/a.csv", "'@st'", &options(&[])),
            "PUT file:///tmp/a.csv '@st'"
        );
    }

    #[test]
    fn stream_put_sql_names_the_file_and_stage_directory() {
        assert_eq!(
            render_stream_put_sql(
                &destination("@st/dir", "name.csv"),
                &options(&[("PARALLEL", "2")])
            ),
            "PUT file://name.csv @st/dir PARALLEL=2"
        );
    }

    #[test]
    fn get_sql_passes_caller_quoting_through() {
        assert_eq!(
            render_get_sql(
                "mystage/prefix1",
                "/tmp/target",
                &options(&[("parallel", "10"), ("pattern", "'.*test.*[.]csv'")]),
            ),
            "GET @mystage/prefix1 file:///tmp/target parallel=10 pattern='.*test.*[.]csv'"
        );
        assert_eq!(
            render_get_sql("'@st/it\\'s'", "'file:///tmp/my dir'", &options(&[])),
            "GET '@st/it\\'s' 'file:///tmp/my dir'"
        );
    }

    #[test]
    fn xp_get_options_keep_a_pattern_as_a_sql_literal() {
        let literal = |value: &str| {
            options(&[("pattern", value)])
                .resolve_for_xp_get()
                .expect("a PATTERN is accepted")
        };
        assert_eq!(literal(r"'.*a\.csv'").as_deref(), Some(r"'.*a\.csv'"));
        assert_eq!(literal("$$.*a$$").as_deref(), Some("$$.*a$$"));
        assert_eq!(literal(".*it's").as_deref(), Some("'.*it''s'"));
        assert_eq!(literal(r".*a\.csv").as_deref(), Some(r"'.*a\\.csv'"));
        assert_eq!(literal(r"a\").as_deref(), Some(r"'a\\'"));
        assert_eq!(literal(r"'it\'s'").as_deref(), Some(r"'it\'s'"));
        assert_eq!(literal("'it''s'").as_deref(), Some("'it''s'"));
        assert_eq!(literal("''").as_deref(), Some("''"));
    }

    #[test]
    fn xp_get_options_reject_a_pattern_that_is_not_one_literal() {
        for value in [
            "'x' or 'y'",
            "'a'; select 'b'",
            r"'abc\'",
            "'''",
            "$$a$$ || $$b$$",
            "$$a$$$",
        ] {
            let err = options(&[("pattern", value)])
                .resolve_for_xp_get()
                .expect_err(value);
            assert_eq!(err.kind(), ErrorKind::InvalidArgument, "{value}");
        }
    }

    #[test]
    fn xp_get_options_reject_a_malformed_parallel() {
        for (name, value) in [("PARALLEL", "0"), ("PARALLEL", "100"), ("parallel", "four")] {
            let err = options(&[(name, value)])
                .resolve_for_xp_get()
                .expect_err("a malformed PARALLEL must be rejected");
            assert_eq!(err.kind(), ErrorKind::InvalidArgument);
        }
    }

    #[test]
    fn xp_get_options_accept_an_empty_pattern_and_ignore_unknown_names() {
        assert!(
            options(&[
                ("PATTERN", ""),
                ("parallel", "4"),
                ("NOT_A_GET_OPTION", "x")
            ])
            .resolve_for_xp_get()
            .is_ok_and(|pattern| pattern.is_none())
        );
    }

    fn sql_upload(local: &str, stage: &str, pairs: &[(&str, &str)]) -> SqlStageTransfer {
        SqlStageTransfer::Upload {
            local_file_name: local.to_string(),
            stage_location: stage.to_string(),
            options: options(pairs),
        }
    }

    fn sql_download(stage: &str, target: &str, pairs: &[(&str, &str)]) -> SqlStageTransfer {
        SqlStageTransfer::Download {
            stage_location: stage.to_string(),
            target_directory: target.to_string(),
            options: options(pairs),
        }
    }

    #[test]
    fn put_sql_splits_into_the_stage_upload_arguments() {
        assert_eq!(
            parse_put_get_sql("PUT file:///tmp/a.csv @st/dir").unwrap(),
            sql_upload("file:///tmp/a.csv", "@st/dir", &[])
        );
        // Operands stay as written; the transfer helpers unquote them once.
        assert_eq!(
            parse_put_get_sql(
                "  -- staged by write_pandas\n put 'file:///tmp/my file.parquet' \
                 '@\"my stage\"/it''s' AUTO_COMPRESS = FALSE overwrite= 'TRUE' PARALLEL =4;"
            )
            .unwrap(),
            sql_upload(
                "'file:///tmp/my file.parquet'",
                "'@\"my stage\"/it''s'",
                &[
                    ("AUTO_COMPRESS", "FALSE"),
                    ("overwrite", "TRUE"),
                    ("PARALLEL", "4")
                ]
            )
        );
        assert_eq!(
            parse_put_get_sql("PUT file:///tmp/a.csv @db.sch.\"my stage\"/x").unwrap(),
            sql_upload("file:///tmp/a.csv", "@db.sch.\"my stage\"/x", &[])
        );
    }

    #[test]
    fn get_sql_splits_into_the_stage_download_arguments_and_keeps_the_pattern_literal() {
        assert_eq!(
            parse_put_get_sql("GET @st/dir/ 'file:///tmp/out dir' PATTERN='.*it''s[.]csv'")
                .unwrap(),
            sql_download(
                "@st/dir/",
                "'file:///tmp/out dir'",
                &[("PATTERN", "'.*it''s[.]csv'")]
            )
        );
        assert_eq!(
            parse_put_get_sql("get '@st' file:///tmp pattern = $$.*a b$$").unwrap(),
            sql_download("'@st'", "file:///tmp", &[("pattern", "$$.*a b$$")])
        );
    }

    #[test]
    fn quoted_operands_are_unquoted_once_with_sql_escapes() {
        let upload = parse_put_get_sql(r"PUT 'file:///tmp/it\'s.csv' @st").unwrap();
        let SqlStageTransfer::Upload {
            local_file_name, ..
        } = upload
        else {
            panic!("expected an upload");
        };
        assert_eq!(local_path(&local_file_name), "/tmp/it's.csv");

        let upload = parse_put_get_sql(r"PUT 'file:///tmp/a\\b.csv' @st").unwrap();
        let SqlStageTransfer::Upload {
            local_file_name, ..
        } = upload
        else {
            panic!("expected an upload");
        };
        assert_eq!(local_path(&local_file_name), r"/tmp/a\b.csv");

        let upload = parse_put_get_sql(r"PUT 'file:///tmp/a\nb.csv' @st").unwrap();
        let SqlStageTransfer::Upload {
            local_file_name, ..
        } = upload
        else {
            panic!("expected an upload");
        };
        assert_eq!(local_path(&local_file_name), r"/tmp/a\nb.csv");

        // The trailing space is part of the file name, and survives one unquote.
        let upload = parse_put_get_sql("PUT 'file:///tmp/a ' @st").unwrap();
        let SqlStageTransfer::Upload {
            local_file_name, ..
        } = upload
        else {
            panic!("expected an upload");
        };
        assert_eq!(local_path(&local_file_name), "/tmp/a ");
        assert_eq!(normalize_stage_location("'''@st'''"), "@'@st'");
    }

    #[test]
    fn comments_between_tokens_are_skipped() {
        for sql in [
            "PUT/* c */file:///tmp/a @st",
            "PUT-- c\nfile:///tmp/a @st",
            "PUT file:///tmp/a @st -- trailing",
            "PUT file:///tmp/a /* c */ @st",
        ] {
            assert_eq!(
                parse_put_get_sql(sql).unwrap(),
                sql_upload("file:///tmp/a", "@st", &[]),
                "{sql}"
            );
        }
        assert_eq!(
            parse_put_get_sql("GET @st file:///tmp /* c */").unwrap(),
            sql_download("@st", "file:///tmp", &[])
        );
        // A comment marker inside a bare token is part of the token.
        assert_eq!(
            parse_put_get_sql("PUT file:///*/a @st").unwrap(),
            sql_upload("file:///*/a", "@st", &[])
        );
    }

    #[test]
    fn option_values_may_end_in_equals_without_swallowing_the_next_option() {
        assert_eq!(
            parse_put_get_sql("GET @st file:///tmp PATTERN=.*= PARALLEL=4").unwrap(),
            sql_download(
                "@st",
                "file:///tmp",
                &[("PATTERN", ".*="), ("PARALLEL", "4")]
            )
        );
        assert_eq!(
            parse_put_get_sql("PUT file:///a @st OVERWRITE = TRUE").unwrap(),
            sql_upload("file:///a", "@st", &[("OVERWRITE", "TRUE")])
        );
    }

    #[test]
    fn put_get_sql_of_another_shape_is_not_supported() {
        for sql in [
            "PUT @st file:///tmp/a.csv",
            "GET file:///tmp @st",
            "PUT file:///tmp/a.csv",
            "PUT 'file:///tmp/a.csv @st",
            "PUT file:///tmp/a.csv @st OVERWRITE",
            "PUT file:///tmp/a.csv @st OVERWRITE TRUE",
            "PUT file:///tmp/a.csv @st OVERWRITE=",
            "PUT file:///tmp/a.csv @st;OVERWRITE=TRUE",
            "PUT file:///tmp/a.csv @st; SELECT 1",
            "GET @st file:///tmp/ /* unterminated",
        ] {
            let err = parse_put_get_sql(sql).expect_err(sql);
            assert_eq!(err.kind(), ErrorKind::NotImplemented, "{sql}");
            assert!(!err.to_string().contains("file:///tmp"), "{sql}: {err}");
        }
    }

    #[test]
    fn pattern_literal_that_closes_early_is_rejected() {
        assert!(sql_string_literal("'a' OR 1=1 --'").is_err());
        assert!(sql_string_literal("$$a$$ OR 1=1 $$b$$").is_err());
        assert_eq!(sql_string_literal("'a'''").unwrap(), "'a'''");
    }

    async fn xp_get_with_an_empty_listing(presets: WrapperPresets) -> Result<usize, ApiError> {
        let (driver, conn) = xp_stage_driver(presets, Arc::new(StageBackend::new("[]", b"")));
        let target = tempfile::tempdir().expect("tempdir");
        let info = driver
            .connection_stage_download(
                None,
                conn,
                "@st/none".to_string(),
                target.path().display().to_string(),
                StageTransferOptions::default(),
            )
            .await?;
        let mut fetcher = driver
            .result_set_get_async_stream(info.handle)
            .await
            .expect("GET result set stream");
        let mut rows = 0;
        while let Some(batch) = fetcher.next_batch().await.expect("GET result batch") {
            rows += batch.num_rows();
        }
        assert_eq!(
            std::fs::read_dir(target.path()).expect("read dir").count(),
            0
        );
        Ok(rows)
    }

    #[tokio::test]
    async fn xp_get_with_an_empty_listing_is_an_empty_result_for_legacy_wrappers() {
        let rows = xp_get_with_an_empty_listing(WrapperPresets::jdbc())
            .await
            .expect("a legacy wrapper gets an empty GET result");
        assert_eq!(rows, 0);
    }

    #[tokio::test]
    async fn xp_get_with_an_empty_listing_is_a_missing_remote_file_otherwise() {
        let err = xp_get_with_an_empty_listing(WrapperPresets::python())
            .await
            .expect_err("an empty listing must fail the GET");
        assert_eq!(err.kind(), ErrorKind::RemoteFileNotFound);
    }

    /// An XP connection served by `backend`, with a session token to send.
    async fn xp_connection(backend: &Arc<StageBackend>) -> (DatabaseDriverV1, Handle) {
        let (driver, conn) = xp_stage_driver(WrapperPresets::python(), Arc::clone(backend));
        // A query reaches the host only with a session token to send.
        let tokens = crate::rest::snowflake::SessionTokens {
            session_token: "session-token".into(),
            master_token: crate::sensitive::SensitiveString::from(""),
            session_id: None,
            session_expires_at: None,
            master_expires_at: None,
            master_validity: None,
        };
        let conn_arc = driver.connections.get_obj(conn).expect("connection");
        super::super::session::test_support::store_host_session(
            &mut *conn_arc.lock().await,
            tokens,
        );
        (driver, conn)
    }

    /// A statement running `sql` on an XP connection served by `backend`.
    async fn xp_statement(sql: &str, backend: &Arc<StageBackend>) -> (DatabaseDriverV1, Handle) {
        let (driver, conn) = xp_connection(backend).await;
        let stmt = driver.statement_new(conn).expect("statement handle");
        driver
            .statement_set_sql_query(stmt, sql.to_string())
            .await
            .expect("statement SQL");
        (driver, stmt)
    }

    /// Runs `sql` as a statement on an XP connection. Returns the outcome and
    /// the SQL the host received through `execute_query`.
    async fn execute_sql_statement(
        sql: &str,
        describe_only: Option<bool>,
    ) -> (Result<ExecuteQueryResult, ApiError>, Vec<String>) {
        let backend = Arc::new(StageBackend::new("[]", b""));
        let (driver, stmt) = xp_statement(sql, &backend).await;
        let result = driver
            .statement_execute_query(None, stmt, None, None, None, describe_only)
            .await;
        (result, backend.queries())
    }

    #[tokio::test]
    async fn cancelling_an_xp_get_aborts_its_stage_listing_as_part_of_the_statement() {
        let backend = Arc::new(StageBackend {
            hang_queries: true,
            lists_with_ls: true,
            ..StageBackend::new("[]", b"")
        });
        let target = tempfile::tempdir().expect("tempdir");
        let sql = format!("GET @st/dir file://{}/", target.path().display());
        let (driver, stmt) = xp_statement(&sql, &backend).await;
        let operation_ctx = OperationCtx::with_own_token();

        let (result, ()) = tokio::join!(
            driver.statement_execute_query(Some(&operation_ctx), stmt, None, None, None, None),
            async {
                backend.query_received.notified().await;
                operation_ctx.token().cancel();
            },
        );

        match result {
            Err(ApiError::Cancelled { abort, .. }) => {
                assert_eq!(abort, Some(CancellationAbortResult::Aborted));
            }
            Err(other) => panic!("expected Cancelled, got {other:?}"),
            Ok(_) => panic!("expected Cancelled, got a result"),
        }
        assert_eq!(backend.queries(), ["ls '@st/dir'"]);
        assert_eq!(backend.cancels(), ["ls '@st/dir'"]);
    }

    async fn set_request_timeout(driver: &DatabaseDriverV1, stmt: Handle, secs: i64) {
        let stmt = driver.statements.get_obj(stmt).expect("statement");
        let conn = Arc::clone(&stmt.lock().await.conn);
        conn.lock().await.connection_seed.insert(
            crate::config::param_registry::param_names::REQUEST_TIMEOUT,
            crate::config::settings::Setting::Int(secs),
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_timed_out_xp_stage_listing_waits_for_its_abort_before_the_get_fails() {
        let backend = Arc::new(StageBackend {
            hang_queries: true,
            lists_with_ls: true,
            cancel_delay: Duration::from_secs(2),
            ..StageBackend::new("[]", b"")
        });
        let target = tempfile::tempdir().expect("tempdir");
        let sql = format!("GET @st/dir file://{}/", target.path().display());
        let (driver, stmt) = xp_statement(&sql, &backend).await;
        set_request_timeout(&driver, stmt, 1).await;
        let started = tokio::time::Instant::now();

        let result = driver
            .statement_execute_query(None, stmt, None, None, None, None)
            .await;

        let Err(err) = result else {
            panic!("a timed-out listing must fail the GET");
        };
        assert!(
            format!("{err:?}").contains("listing the stage failed: Query timed out after 1s"),
            "unexpected: {err:?}"
        );
        assert_eq!(started.elapsed(), Duration::from_secs(3));
        assert_eq!(backend.cancels(), ["ls '@st/dir'"]);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_an_xp_get_after_its_desc_stage_timed_out_reports_the_cancellation() {
        let backend = Arc::new(StageBackend {
            hang_queries: true,
            ls_names: Some(&["st/dir/a.csv"]),
            lists_with_ls: true,
            hang_downloads: true,
            ..StageBackend::new("[]", b"")
        });
        let target = tempfile::tempdir().expect("tempdir");
        let sql = format!("GET @st/dir file://{}/", target.path().display());
        let (driver, stmt) = xp_statement(&sql, &backend).await;
        set_request_timeout(&driver, stmt, 1).await;
        let operation_ctx = OperationCtx::with_own_token();

        let (result, ()) = tokio::join!(
            driver.statement_execute_query(Some(&operation_ctx), stmt, None, None, None, None),
            async {
                backend.download_received.notified().await;
                operation_ctx.token().cancel();
            },
        );

        match result {
            Err(ApiError::Cancelled { abort, .. }) => assert_eq!(abort, None),
            Err(other) => panic!("expected Cancelled, got {other:?}"),
            Ok(_) => panic!("expected Cancelled, got a result"),
        }
        assert_eq!(backend.queries(), ["ls '@st/dir'", "desc stage st"]);
        assert_eq!(backend.cancels(), ["desc stage st"]);
        assert_eq!(backend.download_sources(), ["@st/dir/a.csv"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_xp_upload_stream_holds_a_serialized_session_until_its_abort_settles() {
        let backend = Arc::new(StageBackend {
            hang_queries: true,
            lists_with_ls: true,
            cancel_delay: Duration::from_secs(3),
            ..StageBackend::new("[]", b"")
        });
        let (driver, conn) = xp_connection(&backend).await;
        let conn_arc = driver.connections.get_obj(conn).expect("connection");
        conn_arc.lock().await.connection_seed.insert(
            crate::config::param_registry::param_names::SERIALIZE_SESSION_OPERATIONS,
            crate::config::settings::Setting::Bool(true),
        );
        let upload = driver
            .connection_stage_upload_stream_begin(
                conn,
                "@st/dir/a.csv".to_string(),
                options(&[("OVERWRITE", "FALSE")]),
            )
            .await
            .expect("upload stream");
        let operation_ctx = OperationCtx::with_own_token();

        let (finished_at, session_free_at) = tokio::join!(
            async {
                let result = driver
                    .connection_upload_stream_finish(Some(&operation_ctx), upload)
                    .await;
                match result {
                    Err(ApiError::Cancelled { abort, .. }) => {
                        assert_eq!(abort, Some(CancellationAbortResult::Aborted));
                    }
                    Err(other) => panic!("expected Cancelled, got {other:?}"),
                    Ok(_) => panic!("expected Cancelled, got a result"),
                }
                tokio::time::Instant::now()
            },
            async {
                backend.query_received.notified().await;
                operation_ctx.token().cancel();
                let session = driver.lock_session_if_needed(&conn_arc).await;
                assert!(session.is_some(), "the session is serialized");
                tokio::time::Instant::now()
            },
        );

        assert!(
            session_free_at >= finished_at,
            "the next operation entered the session {:?} before the upload settled",
            finished_at - session_free_at
        );
        assert_eq!(backend.queries(), ["ls '@st/dir/a.csv.gz'"]);
        assert_eq!(backend.cancels(), ["ls '@st/dir/a.csv.gz'"]);
    }

    #[tokio::test]
    async fn put_or_get_sql_the_parser_rejects_fails_without_reaching_the_host() {
        for sql in [
            "PUT file:///tmp/a.csv @st; SELECT 1",
            "GET @st file:///tmp /* unterminated",
        ] {
            let (result, queries) = execute_sql_statement(sql, None).await;
            let Err(err) = result else {
                panic!("{sql} should fail");
            };
            assert_eq!(err.kind(), ErrorKind::NotImplemented, "{sql}");
            assert!(queries.is_empty(), "{sql} reached the host: {queries:?}");
        }
    }

    #[tokio::test]
    async fn put_sql_with_describe_only_is_sent_to_the_host() {
        let sql = "PUT file:///tmp/a.csv @st";
        let (result, queries) = execute_sql_statement(sql, Some(true)).await;
        assert_eq!(queries, [sql.to_string()], "outcome: {:?}", result.err());
    }
}
